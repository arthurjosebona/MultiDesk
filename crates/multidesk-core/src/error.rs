use thiserror::Error;

/// Erros do núcleo do multidesk.
#[derive(Debug, Error)]
pub enum Error {
    #[error("erro de E/S: {0}")]
    Io(#[from] std::io::Error),

    #[error("falha de serialização: {0}")]
    Codec(#[from] postcard::Error),

    #[error("configuração inválida: {0}")]
    Config(String),

    #[error("falha criptográfica (chave incorreta ou dados adulterados)")]
    Crypto,

    #[error("versão de protocolo incompatível: local {local}, remota {remote}")]
    VersionMismatch { local: u16, remote: u16 },

    #[error("violação de protocolo: {0}")]
    Protocol(String),

    #[error("conexão encerrada pelo par remoto")]
    ConnectionClosed,
}

/// Atalho de `Result` com o [`Error`] do núcleo.
pub type Result<T, E = Error> = std::result::Result<T, E>;
