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
use crate::protocol::{ControlMessage, Handshake};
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
    pub async fn send(&mut self, msg: &ControlMessage) -> Result<()> {
        let ciphertext = self.sealer.seal(&msg.encode()?)?;
        self.sink.send(Bytes::from(ciphertext)).await?;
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

/// Executa o handshake do lado cliente (quem iniciou a conexão).
pub async fn client_handshake<S>(io: S, psk: &SharedKey) -> Result<SecureChannel<S>>
where
    S: AsyncRead + AsyncWrite,
{
    let (r, w) = tokio::io::split(io);
    let mut reader = FramedRead::new(r, codec());
    let mut writer = FramedWrite::new(w, codec());

    let client_nonce = random_nonce();
    send_plain(&mut writer, &Handshake::ClientHello { version: PROTOCOL_VERSION, nonce: client_nonce })
        .await?;

    let Handshake::ServerHello { version, nonce: server_nonce } = recv_plain(&mut reader).await? else {
        return Err(Error::Protocol("esperado ServerHello".into()));
    };
    check_version(version)?;

    let keys = SessionKeys::derive(psk, &client_nonce, &server_nonce, Role::Client);
    Ok(finish(reader, writer, &keys))
}

/// Executa o handshake do lado servidor (quem aceitou a conexão).
pub async fn server_handshake<S>(io: S, psk: &SharedKey) -> Result<SecureChannel<S>>
where
    S: AsyncRead + AsyncWrite,
{
    let (r, w) = tokio::io::split(io);
    let mut reader = FramedRead::new(r, codec());
    let mut writer = FramedWrite::new(w, codec());

    let Handshake::ClientHello { version, nonce: client_nonce } = recv_plain(&mut reader).await? else {
        return Err(Error::Protocol("esperado ClientHello".into()));
    };

    // Respondemos mesmo em caso de versão incompatível para que o cliente
    // consiga exibir um erro claro.
    let server_nonce = random_nonce();
    send_plain(&mut writer, &Handshake::ServerHello { version: PROTOCOL_VERSION, nonce: server_nonce })
        .await?;
    check_version(version)?;

    let keys = SessionKeys::derive(psk, &client_nonce, &server_nonce, Role::Server);
    Ok(finish(reader, writer, &keys))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{InputEvent, KeyCode, ScreenSize};

    #[tokio::test]
    async fn handshake_and_bidirectional_messages() {
        let psk = SharedKey::generate();
        let psk2 = psk.clone();
        let (a, b) = tokio::io::duplex(4096);

        let server = tokio::spawn(async move {
            let mut ch = server_handshake(b, &psk2).await.unwrap();
            let hello = ch.receiver.recv().await.unwrap();
            assert!(matches!(hello, ControlMessage::Hello { .. }));
            ch.sender.send(&ControlMessage::Welcome { name: "desktop".into(), audio_port: 0 }).await.unwrap();
            ch.sender
                .send(&ControlMessage::Input(InputEvent::Key { key: KeyCode::KeyM, pressed: true }))
                .await
                .unwrap();
        });

        let mut ch = client_handshake(a, &psk).await.unwrap();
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
            let mut ch = server_handshake(b, &SharedKey::generate()).await.unwrap();
            ch.receiver.recv().await
        });
        let mut ch = client_handshake(a, &SharedKey::generate()).await.unwrap();
        ch.sender.send(&ControlMessage::Ping(1)).await.unwrap();
        assert!(matches!(server.await.unwrap(), Err(Error::Crypto)));
    }
}
