//! Canal de controle seguro sobre qualquer fluxo de bytes (normalmente TCP).
//!
//! Quadros usam prefixo de tamanho (u32, big-endian) e são limitados a
//! [`MAX_FRAME_LEN`]. Após o handshake cada quadro é cifrado com
//! ChaCha20-Poly1305 e contém um [`ControlMessage`] serializado com postcard.

use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

use crate::crypto::{random_nonce, AudioKeys, Role, SessionKeys, SharedKey, StreamOpener, StreamSealer};
use crate::pairing::{Pake, PakeSide};
use crate::protocol::{ControlMessage, Handshake, HelloMode, RejectReason};
use crate::{Error, Result, PROTOCOL_VERSION};

/// Tamanho máximo de um quadro de controle.
pub const MAX_FRAME_LEN: usize = 64 * 1024;

fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder().max_frame_length(MAX_FRAME_LEN).new_codec()
}

/// Metade de envio do canal cifrado.
#[derive(Debug)]
pub struct SecureSender<W> {
    sink: FramedWrite<W, LengthDelimitedCodec>,
    sealer: StreamSealer,
}

impl<W: AsyncWrite + Unpin> SecureSender<W> {
    /// Envia e descarrega imediatamente.
    pub async fn send(&mut self, msg: &ControlMessage) -> Result<()> {
        self.feed(msg).await?;
        self.flush().await
    }

    /// Enfileira sem descarregar; chame [`flush`](Self::flush) depois de um
    /// lote para mandar tudo em poucos segmentos TCP.
    pub async fn feed(&mut self, msg: &ControlMessage) -> Result<()> {
        let ciphertext = self.sealer.seal(&msg.encode()?)?;
        self.sink.feed(Bytes::from(ciphertext)).await?;
        Ok(())
    }

    pub async fn flush(&mut self) -> Result<()> {
        SinkExt::<Bytes>::flush(&mut self.sink).await?;
        Ok(())
    }
}

/// Metade de recepção do canal cifrado.
#[derive(Debug)]
pub struct SecureReceiver<R> {
    stream: FramedRead<R, LengthDelimitedCodec>,
    opener: StreamOpener,
}

impl<R: AsyncRead + Unpin> SecureReceiver<R> {
    /// Aguarda a próxima mensagem. Retorna [`Error::ConnectionClosed`] no EOF.
    pub async fn recv(&mut self) -> Result<ControlMessage> {
        match self.stream.next().await {
            Some(Ok(frame)) => ControlMessage::decode(&self.opener.open(&frame)?),
            Some(Err(e)) => Err(e.into()),
            None => Err(Error::ConnectionClosed),
        }
    }
}

/// Canal estabelecido: metades de controle e chaves do canal de áudio.
#[derive(Debug)]
pub struct SecureChannel<S> {
    pub sender: SecureSender<WriteHalf<S>>,
    pub receiver: SecureReceiver<ReadHalf<S>>,
    pub audio_keys: AudioKeys,
}

type Reader<S> = FramedRead<ReadHalf<S>, LengthDelimitedCodec>;
type Writer<S> = FramedWrite<WriteHalf<S>, LengthDelimitedCodec>;

async fn send_plain<S: AsyncWrite>(w: &mut Writer<S>, msg: &Handshake) -> Result<()> {
    w.send(Bytes::from(postcard::to_stdvec(msg)?)).await?;
    Ok(())
}

async fn recv_plain<S: AsyncRead>(r: &mut Reader<S>) -> Result<Handshake> {
    match r.next().await {
        Some(Ok(frame)) => Ok(postcard::from_bytes(&frame)?),
        Some(Err(e)) => Err(e.into()),
        None => Err(Error::ConnectionClosed),
    }
}

fn check_version(remote: u16) -> Result<()> {
    if remote == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(Error::VersionMismatch { local: PROTOCOL_VERSION, remote })
    }
}

fn finish<S>(reader: Reader<S>, writer: Writer<S>, keys: &SessionKeys) -> SecureChannel<S> {
    let (sealer, opener) = keys.control();
    SecureChannel {
        sender: SecureSender { sink: writer, sealer },
        receiver: SecureReceiver { stream: reader, opener },
        audio_keys: keys.audio(),
    }
}

/// Identidade de um dispositivo trocada no handshake (em texto claro).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub device_id: String,
    pub name: String,
}

/// Como o cliente se autentica.
#[derive(Debug, Clone)]
pub enum ClientAuth {
    /// Chave obtida em um pareamento anterior.
    Key(SharedKey),
    /// Código de 6 dígitos exibido no host (pareamento).
    Code(String),
}

/// Sessão estabelecida do lado cliente.
#[derive(Debug)]
pub struct ClientSession<S> {
    pub channel: SecureChannel<S>,
    pub server: Identity,
}

/// Executa o handshake do lado cliente (quem iniciou a conexão).
///
/// Retorna [`Error::Rejected`] se o host recusar (ex.: dispositivo não
/// pareado). Com um código errado o handshake conclui, mas a primeira
/// mensagem cifrada falha — o pareamento detecta isso.
pub async fn client_handshake<S>(io: S, me: &Identity, auth: ClientAuth) -> Result<ClientSession<S>>
where
    S: AsyncRead + AsyncWrite,
{
    let (r, w) = tokio::io::split(io);
    let mut reader = FramedRead::new(r, codec());
    let mut writer = FramedWrite::new(w, codec());

    let (mode, pake) = match &auth {
        ClientAuth::Key(_) => (HelloMode::Connect, None),
        ClientAuth::Code(code) => {
            let (state, msg) = Pake::start(PakeSide::Client, code);
            (HelloMode::Pair { pake: msg }, Some(state))
        }
    };
    let client_nonce = random_nonce();
    let hello = Handshake::ClientHello {
        version: PROTOCOL_VERSION,
        nonce: client_nonce,
        device_id: me.device_id.clone(),
        name: me.name.clone(),
        mode,
    };
    send_plain(&mut writer, &hello).await?;

    let (server_nonce, server, server_pake) = match recv_plain(&mut reader).await? {
        Handshake::ServerHello { version, nonce, device_id, name, pake } => {
            check_version(version)?;
            (nonce, Identity { device_id, name }, pake)
        }
        Handshake::Reject { version, reason } => {
            if reason == RejectReason::VersionMismatch {
                return Err(Error::VersionMismatch { local: PROTOCOL_VERSION, remote: version });
            }
            return Err(Error::Rejected(reason));
        }
        Handshake::ClientHello { .. } => return Err(Error::Protocol("esperado ServerHello".into())),
    };

    let key = match (auth, pake, server_pake) {
        (ClientAuth::Key(key), None, _) => key,
        (ClientAuth::Code(_), Some(state), Some(msg)) => state.finish(&msg)?,
        _ => return Err(Error::Protocol("resposta de pareamento ausente".into())),
    };
    let keys = SessionKeys::derive(&key, &client_nonce, &server_nonce, Role::Client);
    Ok(ClientSession { channel: finish(reader, writer, &keys), server })
}

/// Pedido de conexão visto pelo host, antes de decidir se aceita.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientRequest {
    pub peer: Identity,
    /// `true` se o cliente quer parear (enviou um código).
    pub pairing: bool,
}

/// Decisão do host sobre um pedido de conexão.
#[derive(Debug, Clone)]
pub enum Admission {
    /// Conexão normal com a chave de pareamento deste cliente.
    Key(SharedKey),
    /// Pareamento com o código atualmente exibido no host.
    Pair(String),
    Reject(RejectReason),
}

/// Sessão estabelecida do lado servidor.
#[derive(Debug)]
pub struct ServerSession<S> {
    pub channel: SecureChannel<S>,
    pub peer: Identity,
    pub pairing: bool,
}

/// Executa o handshake do lado servidor (quem aceitou a conexão).
///
/// `admit` decide, a partir da identidade do cliente, qual chave usar ou se
/// a conexão deve ser recusada.
pub async fn server_handshake<S, F>(io: S, me: &Identity, admit: F) -> Result<ServerSession<S>>
where
    S: AsyncRead + AsyncWrite,
    F: FnOnce(&ClientRequest) -> Admission,
{
    let (r, w) = tokio::io::split(io);
    let mut reader = FramedRead::new(r, codec());
    let mut writer = FramedWrite::new(w, codec());

    let Handshake::ClientHello { version, nonce: client_nonce, device_id, name, mode } =
        recv_plain(&mut reader).await?
    else {
        return Err(Error::Protocol("esperado ClientHello".into()));
    };

    // Respondemos mesmo em caso de versão incompatível para que o cliente
    // consiga exibir um erro claro.
    if version != PROTOCOL_VERSION {
        let reject = Handshake::Reject { version: PROTOCOL_VERSION, reason: RejectReason::VersionMismatch };
        send_plain(&mut writer, &reject).await?;
        return Err(Error::VersionMismatch { local: PROTOCOL_VERSION, remote: version });
    }

    let request =
        ClientRequest { peer: Identity { device_id, name }, pairing: matches!(mode, HelloMode::Pair { .. }) };
    let admission = match (admit(&request), &mode) {
        // Um cliente que pede pareamento não pode usar uma chave existente.
        (Admission::Key(_), HelloMode::Pair { .. }) => Admission::Reject(RejectReason::PairingUnavailable),
        (Admission::Pair(_), HelloMode::Connect) => Admission::Reject(RejectReason::NotPaired),
        (a, _) => a,
    };

    let server_nonce = random_nonce();
    let (key, pake_reply) = match (admission, mode) {
        (Admission::Reject(reason), _) => {
            send_plain(&mut writer, &Handshake::Reject { version: PROTOCOL_VERSION, reason }).await?;
            return Err(Error::Rejected(reason));
        }
        (Admission::Key(key), _) => (key, None),
        (Admission::Pair(code), HelloMode::Pair { pake }) => {
            let (state, reply) = Pake::start(PakeSide::Server, &code);
            (state.finish(&pake)?, Some(reply))
        }
        (Admission::Pair(_), HelloMode::Connect) => unreachable!("tratado acima"),
    };
    let hello = Handshake::ServerHello {
        version: PROTOCOL_VERSION,
        nonce: server_nonce,
        device_id: me.device_id.clone(),
        name: me.name.clone(),
        pake: pake_reply,
    };
    send_plain(&mut writer, &hello).await?;

    let keys = SessionKeys::derive(&key, &client_nonce, &server_nonce, Role::Server);
    Ok(ServerSession { channel: finish(reader, writer, &keys), peer: request.peer, pairing: request.pairing })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{InputEvent, KeyCode, ScreenSize};

    fn id(name: &str) -> Identity {
        Identity { device_id: format!("id-{name}"), name: name.into() }
    }

    #[tokio::test]
    async fn handshake_and_bidirectional_messages() {
        let key = SharedKey::generate();
        let key2 = key.clone();
        let (a, b) = tokio::io::duplex(4096);

        let server = tokio::spawn(async move {
            let session = server_handshake(b, &id("desktop"), |req| {
                assert_eq!(req.peer.name, "notebook");
                assert!(!req.pairing);
                Admission::Key(key2)
            })
            .await
            .unwrap();
            let mut ch = session.channel;
            let hello = ch.receiver.recv().await.unwrap();
            assert!(matches!(hello, ControlMessage::Hello { .. }));
            ch.sender.send(&ControlMessage::Welcome { name: "desktop".into(), audio_port: 0 }).await.unwrap();
            ch.sender
                .send(&ControlMessage::Input(InputEvent::Key { key: KeyCode::KeyM, pressed: true }))
                .await
                .unwrap();
        });

        let session = client_handshake(a, &id("notebook"), ClientAuth::Key(key)).await.unwrap();
        assert_eq!(session.server, id("desktop"));
        let mut ch = session.channel;
        ch.sender
            .send(&ControlMessage::Hello {
                name: "notebook".into(),
                screen: ScreenSize::new(1366, 768),
                audio_port: 0,
            })
            .await
            .unwrap();
        assert!(matches!(ch.receiver.recv().await.unwrap(), ControlMessage::Welcome { .. }));
        assert_eq!(
            ch.receiver.recv().await.unwrap(),
            ControlMessage::Input(InputEvent::Key { key: KeyCode::KeyM, pressed: true })
        );
        server.await.unwrap();
        assert!(matches!(ch.receiver.recv().await, Err(Error::ConnectionClosed)));
    }

    #[tokio::test]
    async fn mismatched_keys_fail_on_first_message() {
        let (a, b) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            let s = server_handshake(b, &id("desktop"), |_| Admission::Key(SharedKey::generate())).await;
            s.unwrap().channel.receiver.recv().await
        });
        let mut ch =
            client_handshake(a, &id("nb"), ClientAuth::Key(SharedKey::generate())).await.unwrap().channel;
        ch.sender.send(&ControlMessage::Ping(1)).await.unwrap();
        assert!(matches!(server.await.unwrap(), Err(Error::Crypto)));
    }

    #[tokio::test]
    async fn unknown_device_is_rejected() {
        let (a, b) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            server_handshake(b, &id("desktop"), |_| Admission::Reject(RejectReason::NotPaired)).await
        });
        let err = client_handshake(a, &id("nb"), ClientAuth::Key(SharedKey::generate())).await.unwrap_err();
        assert!(matches!(err, Error::Rejected(RejectReason::NotPaired)));
        assert!(matches!(server.await.unwrap(), Err(Error::Rejected(RejectReason::NotPaired))));
    }

    async fn pair_with(
        server_code: &'static str,
        typed: &str,
    ) -> (Result<ControlMessage>, Result<ControlMessage>) {
        let (a, b) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            let s = server_handshake(b, &id("desktop"), |req| {
                assert!(req.pairing);
                Admission::Pair(server_code.into())
            })
            .await
            .unwrap();
            let mut ch = s.channel;
            let got = ch.receiver.recv().await;
            if got.is_ok() {
                ch.sender.send(&ControlMessage::Paired { key: "k".into() }).await.unwrap();
            }
            got
        });
        let mut ch = client_handshake(a, &id("nb"), ClientAuth::Code(typed.into())).await.unwrap().channel;
        ch.sender.send(&ControlMessage::PairConfirm).await.unwrap();
        let client_got = ch.receiver.recv().await;
        (server.await.unwrap(), client_got)
    }

    #[tokio::test]
    async fn pairing_with_right_code_succeeds() {
        let (server, client) = pair_with("123456", "123456").await;
        assert_eq!(server.unwrap(), ControlMessage::PairConfirm);
        assert_eq!(client.unwrap(), ControlMessage::Paired { key: "k".into() });
    }

    #[tokio::test]
    async fn pairing_with_wrong_code_fails_on_both_sides() {
        let (server, client) = pair_with("123456", "654321").await;
        assert!(matches!(server, Err(Error::Crypto)));
        assert!(client.is_err());
    }

    #[tokio::test]
    async fn connect_request_cannot_be_admitted_as_pairing() {
        let (a, b) = tokio::io::duplex(4096);
        tokio::spawn(
            async move { server_handshake(b, &id("desktop"), |_| Admission::Pair("1".into())).await },
        );
        let err = client_handshake(a, &id("nb"), ClientAuth::Key(SharedKey::generate())).await.unwrap_err();
        assert!(matches!(err, Error::Rejected(RejectReason::NotPaired)));
    }
}
