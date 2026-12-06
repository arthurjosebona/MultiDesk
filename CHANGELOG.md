# Changelog

Todas as mudanças relevantes do multidesk são registradas aqui.
O formato segue [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/)
e o projeto adota [Versionamento Semântico](https://semver.org/lang/pt-BR/).

## [Não lançado]

## [0.1.0] - 2026-12-06

Primeira versão de teste.

### Adicionado
- Compartilhamento de mouse e teclado entre computadores na rede local, com
  layout de telas configurável (esquerda, direita, acima, abaixo).
- Tecla Scroll Lock para devolver o foco ao computador principal.
- Encaminhamento de áudio bidirecional em tempo real (PCM 16 bits, 48 kHz,
  quadros de 10 ms) com jitter buffer e latência alvo configurável.
- Captura do áudio do sistema via loopback WASAPI no Windows.
- Canal de controle e áudio cifrados com ChaCha20-Poly1305 e chaves de sessão
  derivadas por HKDF-SHA256 a partir de uma chave compartilhada de 256 bits.
- Reconexão automática do cliente e liberação de teclas presas ao perder a conexão.
- CLI `multidesk` com os comandos `init`, `server`, `client`, `devices`,
  `keygen` e `config-path`.
- Binário Windows declarado como "DPI aware" (Per-Monitor V2).

[Não lançado]: https://github.com/arthurjosebona/MultiDesk/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/arthurjosebona/MultiDesk/releases/tag/v0.1.0
