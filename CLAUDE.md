# CLAUDE.md

Guia para o Claude (e para pessoas) trabalharem neste repositório.

## Sobre o projeto

O **multidesk** é um projeto autoral e independente, concebido e arquitetado
de forma orientada pelo Claude: a escolha da stack, o desenho dos crates, o
protocolo de rede, o modelo de segurança e o código inicial foram produzidos
em sessões de desenvolvimento com o Claude Code, com revisão e direção humanas.
Novas contribuições seguem o mesmo fluxo: o Claude propõe e implementa, os
testes e a revisão humana validam.

O objetivo é compartilhar **mouse e teclado** de um computador principal com
computadores vizinhos na rede local e **encaminhar áudio nos dois sentidos**
(microfone do principal → cliente; som do cliente → fone do principal), para
que um headset ligado ao desktop sirva, por exemplo, ao Discord rodando no
notebook.

## Comandos

```powershell
cargo build                                   # build de desenvolvimento (`multidesk` e `multidesk-gui`)
cargo build --release                         # binário otimizado em target/release/
cargo test --workspace                        # todos os testes
cargo test -p multidesk-core                  # testes de um crate
cargo test -p multidesk-core topology         # testes cujo nome contém "topology"
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo run -p multidesk-gui                    # interface gráfica
cargo run --bin multidesk -- devices           # lista dispositivos de áudio
cargo run --bin multidesk -- -v server         # servidor com logs de debug
cargo run --bin multidesk -- pair             # pareia com o código exibido no host
cargo run --bin multidesk -- client           # conecta ao host pareado
cargo run --bin multidesk -- start            # roda o papel lembrado em segundo plano
cargo run --bin multidesk -- status           # / stop — consulta ou para o segundo plano
```

No Linux, o build precisa de: `pkg-config libasound2-dev libx11-dev libxtst-dev libxi-dev`
(e `libevdev-dev` para a feature `linux-grab`); a interface gráfica também usa
`libxkbcommon-dev libgl1-mesa-dev`. No Windows, das MSVC Build Tools.

`MULTIDESK_GUI_SNAPSHOT=<pasta> cargo run -p multidesk-gui` abre a interface,
salva um PNG de cada tela na pasta e fecha — útil para conferir mudanças visuais.

O CI (`.github/workflows/ci.yml`) roda fmt, clippy com `-D warnings` e os testes
em Windows e Ubuntu. Deixe os três passando antes de concluir qualquer tarefa.

## Releases

1. Atualize `version` em `[workspace.package]` no `Cargo.toml` e rode `cargo build` (atualiza o `Cargo.lock`).
2. Registre as mudanças no `CHANGELOG.md` e crie `docs/releases/vX.Y.Z.md` (corpo da release).
3. Faça commit, crie a tag anotada `vX.Y.Z` e envie: `git push origin main --follow-tags`.
4. O workflow `.github/workflows/release.yml` gera e testa os pacotes —
   Windows: `setup.exe` (Inno Setup), `.msi` (WiX 5) e `portable.zip`; Linux:
   `.deb` (cargo-deb), `.rpm` (cargo-generate-rpm), `.AppImage` e `.tar.gz` —
   e publica a release com `SHA256SUMS.txt`. Versões `0.x` e tags com sufixo
   (`-rc.1`) saem como pré-lançamento.
5. Mudanças em `packaging/` enviadas à `main` disparam o mesmo workflow sem
   publicar: confira os artefatos antes de criar a tag.

Arquivos de empacotamento ficam em `packaging/` (ícones gerados por
`packaging/assets/generate_icons.py`). Metadados de `.deb`/`.rpm` estão em
`crates/multidesk-cli/Cargo.toml`. Nunca altere o `UpgradeCode` do MSI nem o
`AppId` do Inno Setup: eles identificam o produto para atualizações.

## Organização do código

```
crates/
  multidesk-core/    lógica pura e testável, sem dependência de dispositivo
    input.rs         InputEvent, KeyCode (lista canônica via with_key_list!), ScreenSize
    protocol.rs      Handshake (claro) e ControlMessage (cifrado)
    crypto.rs        chave de pareamento, HKDF-SHA256, ChaCha20-Poly1305
    pairing.rs       código de 6 dígitos, SPAKE2, identificador do dispositivo
    discovery.rs     mensagens de busca de hosts (UDP broadcast)
    transport.rs     handshake (Connect ou Pair) + canal TCP enquadrado e cifrado
    topology.rs      FocusRouter: máquina de estados de foco entre telas
    audio.rs         formato do fio, PCM16, pacote UDP, remix, resampler, jitter buffer
    clipboard.rs     conteúdo da área de transferência, fatiamento e remontagem
    config.rs        multidesk.toml, pareamentos, papel (Role), ReloadKind, DeviceSelector
    service.rs       controle do segundo plano: socket local + arquivo multidesk.service
  multidesk-input/   captura (rdev::grab/listen) e injeção (rdev::simulate)
  multidesk-audio/   cpal + rtrb + UDP: AudioLink bidirecional
  multidesk-clipboard/ arboard: observa e aplica a área de transferência (thread própria)
  multidesk-daemon/  servidor: listener TCP, sessões, captura → roteador → clientes
  multidesk-client/  cliente: busca do host, pareamento, conexão com reconexão, injeção, áudio
  multidesk-cli/     binário `multidesk` (clap); sem argumentos = `start`
    service.rs       laço do serviço (host/cliente), recarga da config, processo oculto
    autostart.rs     início automático (chave Run no Windows, XDG autostart no Linux)
  multidesk-gui/     binário `multidesk-gui` (egui/eframe 0.38, Rust >= 1.95)
    app.rs           janela: barra de IPs, navegação, barra de status, modo snapshot
    services.rs      Controller: roda servidor/cliente em runtimes tokio próprios
    background.rs    acompanha, inicia e para o serviço em segundo plano (via CLI)
    logs.rs          camada tracing → buffer exibido na tela de logs
    net.rs           descoberta e ordenação dos IPs locais
    views/           telas host, client, layout (editor de monitores), logs, settings (Avançado)
```

Regra de dependência: `core` não depende de nenhum outro crate interno nem de
APIs de plataforma. `input`, `audio` e `clipboard` dependem só de `core`. `daemon` e `client`
compõem os anteriores. `cli` faz o parsing de argumentos e roda o serviço (`run_with`) em primeiro
ou segundo plano; `gui` chama `run_with` e acompanha o estado por
`multidesk_core::events::ServiceEvent`, e controla o segundo plano chamando o
executável `multidesk`.

A GUI exige Rust 1.95 (`rust-version` próprio no crate); os demais crates
mantêm a MSRV 1.80 do workspace.

## Invariantes de arquitetura

Mantenha estas regras ao alterar o código:

1. **Callbacks de tempo real** (`cpal`) não alocam, não bloqueiam e não fazem
   log em caminho feliz. Comunicação só por `rtrb` (SPSC, sem lock).
2. **Hook de captura** (`rdev::grab`) precisa retornar rápido. Rede e
   reposicionamento de cursor são despachados para outras threads.
3. **Ordem de locks no daemon**: nunca segure `router` e `peers` ao mesmo
   tempo. Colete `RouterAction`s e despache depois de soltar o lock.
4. **Streams do cpal não são `Send`**: criados e descartados na thread
   `multidesk-audio-tx`.
5. **Segurança**: todo tráfego após o handshake é cifrado e autenticado.
   Nunca registre eventos de teclado em log de nível `info` ou superior
   (podem conter senhas). Nunca versione arquivos `multidesk.toml` reais.
6. **Protocolo**: qualquer mudança incompatível em `ControlMessage`, no
   handshake ou no pacote de áudio exige incrementar `PROTOCOL_VERSION`.
7. **Pareamento**: o código de 6 dígitos só é usado como senha do SPAKE2;
   nunca o envie nem o registre fora da tela/terminal do host. Cada cliente
   tem a própria chave (`[[server.paired]]`); o servidor rejeita
   identificadores desconhecidos com `Reject { NotPaired }`. Um pedido de
   conexão nunca pode ser admitido como pareamento e vice-versa.
8. **Portas automáticas**: nada deve exigir porta fixa. O host anuncia a porta
   TCP real pela descoberta; portas configuráveis só em "Avançado".
9. **Eco do reposicionamento**: no `FocusRouter`, o `MouseMove` que confirma o
   warp para a âncora deve passar (`Decision::Pass`) e os deltas são medidos
   a partir da posição ecoada, não da âncora teórica.
10. **Latência do mouse**: entrada tem prioridade (`biased`) nos laços de
    sessão; o host envia em lote (`feed` + um `flush`) e host e cliente
    aplicam `coalesce_mouse_moves` (posições absolutas: só a última de uma
    sequência importa). Nada pode represar o canal TCP: a área de
    transferência vai em pedaços de 16 KiB espaçados por `CLIPBOARD_PACE`.
    Datagramas de áudio precisam caber numa MTU de 1500 bytes (há teste).
11. **Área de transferência**: nunca registre o conteúdo (pode ter senhas),
    só `describe()`. O que é aplicado vindo do par não pode voltar como
    mudança local (evita eco infinito entre os computadores).
12. **Teclas presas**: o cliente libera teclas e botões pressionados ao
   receber `Leave` e ao perder a conexão. Preserve esse comportamento.
13. `unsafe` é proibido no workspace (`unsafe_code = "forbid"`).
14. **Captura única por processo**: `rdev::grab` só pode ser iniciado uma vez;
   o daemon usa um `CaptureHub` global que encaminha eventos ao servidor
   ativo. Parar e reiniciar o host na GUI reaproveita a mesma captura.
15. **GUI não bloqueia**: a thread da interface nunca espera rede ou áudio;
    serviços rodam em runtimes próprios e reportam por `EventSink`.
16. **Segundo plano**: só um serviço por configuração (`ControlServer`
    recusa um segundo). A GUI para o serviço em segundo plano antes de rodar
    host/cliente na janela. O log do segundo plano vai para arquivo, então
    nada sensível (código de pareamento, teclas, área de transferência) pode
    ir para o log. No Windows, nunca leia a saída de `multidesk start` por
    pipe: o processo oculto herda os handles e a leitura não termina — a GUI
    usa arquivos temporários.

## Convenções

- Rust 2021, MSRV 1.80, `rustfmt.toml` com largura 110.
- Erros: `thiserror` nas bibliotecas, `anyhow` apenas em `daemon`, `client`, `cli` e `gui`.
- Logs com `tracing`; mensagens voltadas ao usuário em português.
- Comentários e documentação em português; identificadores em inglês.
- Lógica nova deve nascer testável em `multidesk-core` sempre que possível;
  crates de plataforma ficam finos.
- Testes unitários ao lado do código (`#[cfg(test)] mod tests`).

## Fluxos principais

**Entrada:** `rdev::grab` (servidor) → `InputEvent` → `FocusRouter::handle` →
`Decision` (bloquear ou não localmente) + `RouterAction`s → `ControlMessage`
cifrada via TCP → cliente → `Injector` → `rdev::simulate`.

**Áudio:** dispositivo → callback cpal → `rtrb` → thread tx (remix + resample
para 48 kHz estéreo, quadros de 5 ms, PCM16, ChaCha20-Poly1305) → UDP →
thread rx do par (decifra, `JitterBuffer`, converte ao formato do dispositivo)
→ `rtrb` → callback cpal de reprodução (com pré-enchimento em `target_latency_ms`).

## Próximos passos sugeridos

- Ícone na bandeja do sistema para o serviço em segundo plano.

- Codec Opus opcional (byte de codec já reservado no pacote).
- Arquivos na área de transferência (CF_HDROP / text/uri-list).
- Suporte a múltiplos monitores no servidor (layout por monitor).
- Backend de entrada para Wayland (libei / portal RemoteDesktop).
- Mixer para áudio de múltiplos clientes simultâneos.
