# Changelog

Todas as mudanças relevantes do multidesk são registradas aqui.
O formato segue [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/)
e o projeto adota [Versionamento Semântico](https://semver.org/lang/pt-BR/).

## [Não lançado]

## [0.5.0] - 2026-12-10

### Adicionado
- **Segundo plano sem janela**: a interface passa a ser só para configurar.
  O botão **Rodar em segundo plano e fechar** (abas Host, Cliente e
  Configurações) entrega o serviço ao `multidesk` (CLI), que roda escondido
  e com log em `multidesk.log`. Das próximas vezes basta um duplo clique no
  `multidesk` — sem argumentos ele equivale a `multidesk start`.
- O papel do computador fica lembrado em `role = "host" | "client"` no
  `multidesk.toml`. É gravado ao iniciar o host ou o cliente (pela interface,
  por `server`/`client` ou por `pair`); arquivos antigos têm o papel deduzido
  dos pareamentos.
- Comandos `multidesk start`, `stop`, `status`, `run` e
  `autostart on|off|status`. O início automático usa a chave `Run` do
  usuário no Windows e `~/.config/autostart` no Linux; também há uma opção na
  interface.
- O serviço em segundo plano aplica sozinho o que for salvo na interface:
  layout e pareados na hora, áudio/rede/papel com um reinício rápido. Em
  segundo plano, falhas do host são tentadas de novo a cada 5 s.
- A interface mostra "Segundo plano · host/cliente" no topo e, ao iniciar o
  host ou o cliente na janela, para antes o serviço em segundo plano (só um
  roda por vez; um segundo `start` não duplica o serviço).
- Atalhos "Iniciar em segundo plano" e "Parar segundo plano" no menu Iniciar
  (instaladores `.exe` e `.msi`), no lugar dos atalhos de terminal. O
  desinstalador para o serviço e remove o início automático.

### Alterado
- O código de pareamento não aparece mais no log (só na tela da interface e
  no terminal de `multidesk server`), já que o log em segundo plano vai para
  arquivo.
- Arquivos `multidesk.toml` com `role` não são lidos pela v0.4.x (o protocolo
  de rede não mudou: v0.4.0 e v0.5.0 conectam entre si).

## [0.4.0] - 2026-12-06

### Adicionado
- **Área de transferência compartilhada** (texto e imagens PNG) entre host e
  clientes, nos dois sentidos, com envio em pedaços espaçados para não
  atrasar o mouse. Novo crate `multidesk-clipboard`; opção em Configurações
  e `[clipboard] enabled`.
- Latência da rede (ida e volta do keep-alive) nas telas Host e Cliente, com
  aviso no log acima de 250 ms.
- Medidores de nível do áudio enviado e recebido.
- Aviso quando o lado de gravação do cabo virtual (ex.: "CABLE Output") não é
  o microfone padrão do Windows — necessário para apps como o WhatsApp — com
  botão que abre Som → Gravação.

### Alterado
- Protocolo v3 (incompatível com a v0.3.x).
- Quadros de áudio de 5 ms: cada datagrama (~1 KB) cabe numa MTU de 1500
  bytes. Os de 10 ms (~1,9 KB) eram fragmentados pelo IP, e no Wi-Fi a perda
  de um fragmento derruba o quadro e congestiona a rede.

### Corrigido
- Travadas e atraso do mouse: o host envia eventos em lote com um único
  flush, e host e cliente descartam posições intermediárias do cursor quando
  há atraso (como o Deskflow, que só aplica a posição mais recente), em vez
  de reproduzir depois todo o caminho acumulado.

## [0.3.1] - 2026-12-06

### Corrigido
- **Som do notebook não chegava ao fone do host**: os dispositivos de áudio
  eram os mesmos para host e cliente, então o cliente enviava o próprio
  microfone em vez do som do sistema. O cliente agora tem dispositivos
  próprios (`client_capture`, padrão `"loopback"` no Windows, e
  `client_playback`).
- **Microfone do host saindo nos alto-falantes do notebook**: por padrão
  (`client_playback = "auto"`) ele toca em um cabo de áudio virtual
  (VB-Audio CABLE, VoiceMeeter, VAC…) para virar o microfone do Discord;
  sem cabo, não é reproduzido e a interface explica como instalar um.

### Adicionado
- Seletores de dispositivo `"auto"` (cabo virtual) e `"none"` (desliga a
  direção), também disponíveis na interface.
- Log informa quando o áudio do par começa a chegar e quantos quadros foram
  recebidos, perdidos ou descartados.

## [0.3.0] - 2026-12-06

### Adicionado
- **Pareamento por código de 6 dígitos** (estilo AnyDesk): o host exibe o
  código, o cliente o digita uma vez. Usa SPAKE2, troca o código após 3 erros
  e a cada pareamento, e grava uma chave de 256 bits por dispositivo.
- **Busca automática de hosts** na rede local (broadcast UDP 24802): o cliente
  encontra o host pareado mesmo que o IP dele mude.
- CLI: comandos `multidesk pair` e `multidesk hosts`.
- Interface: código de pareamento em destaque na tela Host, lista de
  computadores pareados com opção de esquecer, lista de hosts encontrados na
  tela Cliente e nova aba **Configurações** com a seção **Avançado** (portas,
  busca, endereço fixo do host, reconexão e latência do áudio).
- Início automático do host ou do cliente ao abrir a interface.
- A interface respeita `MULTIDESK_CONFIG`, como a CLI.

### Alterado
- **Portas automáticas**: o host usa a próxima porta TCP livre se a 24800
  estiver ocupada e o áudio usa portas UDP automáticas.
- Protocolo v2 (incompatível com a v0.2.0): o handshake leva identificador e
  nome do dispositivo e pode recusar clientes não pareados.
- A chave compartilhada (`secret`) e o comando `keygen` foram removidos;
  arquivos antigos continuam abrindo, mas é preciso parear de novo.

### Corrigido
- Mouse parado no canto da tela do host ao passar para o cliente: o
  reposicionamento do cursor agora chega ao sistema e os deslocamentos são
  medidos a partir da posição real, então o mouse se move no cliente.

## [0.2.0] - 2026-12-06

### Adicionado
- Interface gráfica `multidesk-gui` (egui/eframe), que abre em janela normal
  (1180×760, centralizada, sem tela cheia):
  - IPs locais sempre visíveis no topo, com clique para copiar e adaptadores
    virtuais (WSL, Hyper-V, VPN) agrupados em "+N";
  - tela **Host**: iniciar/parar o servidor, endereços para os clientes, nome,
    porta, chave compartilhada (mostrar, copiar, gerar) e áudio;
  - tela **Cliente**: endereço do host, chave, reconexão e áudio (incluindo
    loopback do sistema no Windows);
  - tela **Monitores**: editor de arrastar e soltar para posicionar cada
    cliente em uma borda da tela do host, aplicado ao vivo;
  - tela **Logs**: filtros por nível e texto, nível de captura ajustável,
    copiar e salvar em arquivo.
- Instaladores e pacotes passam a incluir `multidesk-gui`, que vira o atalho
  principal; o AppImage abre a interface quando executado sem argumentos.

### Alterado
- O servidor aceita clientes ainda não posicionados no layout (ficam
  conectados até receberem uma borda) e permite trocar o layout em execução.
- `multidesk-daemon` e `multidesk-client` expõem `run_with`, com eventos de
  status para a interface.

## [0.1.1] - 2026-12-06

Primeira versão de teste com pacotes binários.

### Adicionado
- Instalador Windows `.exe` (Inno Setup) com atalhos no Menu Iniciar, opção
  de adicionar ao PATH e regra no Firewall do Windows.
- Instalador Windows `.msi` (WiX) para instalação gerenciada/silenciosa.
- Pacote portátil `.zip` para Windows com modo portátil (`portable.txt`).
- Pacotes Linux `.deb`, `.rpm`, `.AppImage` e `.tar.gz`, com atalho
  `.desktop` e ícone.
- Ícone do aplicativo e informações de versão embutidos no executável.
- Arquivo `SHA256SUMS.txt` em cada release.

### Alterado
- O manifesto do Windows passou a ser embutido via `winresource` (mantém o
  modo "DPI aware" Per-Monitor V2).

## [0.1.0] - 2026-12-06

Versão inicial do código (tag sem pacotes binários publicados).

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

[Não lançado]: https://github.com/arthurjosebona/MultiDesk/compare/v0.5.0...HEAD
[0.5.0]: https://github.com/arthurjosebona/MultiDesk/releases/tag/v0.5.0
[0.4.0]: https://github.com/arthurjosebona/MultiDesk/releases/tag/v0.4.0
[0.3.1]: https://github.com/arthurjosebona/MultiDesk/releases/tag/v0.3.1
[0.3.0]: https://github.com/arthurjosebona/MultiDesk/releases/tag/v0.3.0
[0.2.0]: https://github.com/arthurjosebona/MultiDesk/releases/tag/v0.2.0
[0.1.1]: https://github.com/arthurjosebona/MultiDesk/releases/tag/v0.1.1
[0.1.0]: https://github.com/arthurjosebona/MultiDesk/releases/tag/v0.1.0
