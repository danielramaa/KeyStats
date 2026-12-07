# KeyStats — Plano do projeto

App Windows que corre 24h na bandeja e recolhe **estatísticas agregadas** de teclado e rato
(nunca o texto escrito), com uma janela Win32 nativa para ver heatmaps e gráficos.

## Objetivos

- **Leve:** < 8 MB de RAM em segundo plano, ~0% de CPU, um único `.exe` (1–3 MB).
- **Privado:** só contagens. Nada de sequências de teclas, títulos de janelas ou texto.
- **Simples:** interface Win32 nativa (abas, listas, combos) + heatmaps desenhados com GDI.
- **Robusto:** se o PC desligar de repente, perde no máximo 60 s de dados.

## Stack

| Parte | Tecnologia |
|---|---|
| Linguagem | Rust (stable), alvo `x86_64-pc-windows-msvc` |
| API Windows | crate `windows-sys` (FFI direto: hooks, processos, registo) |
| Bandeja | Win32 direto (`Shell_NotifyIconW`, janela invisível, menu de contexto) |
| Interface | Win32 direto (`windows-sys`): botões, combo, ListView (comctl32 v6) e áreas desenhadas em GDI. O NWG ficou de fora porque já não tem manutenção, usa o crate antigo `winapi` e os heatmaps são desenhados à mão de qualquer forma. |
| Base de dados | crate `rusqlite` com feature `bundled`, modo WAL |
| Desenho | GDI (double buffering com `CreateCompatibleDC`) |

Dados em `%LOCALAPPDATA%\KeyStats\stats.db`.

## Arquitetura

```
┌─────────────────────┐   mpsc    ┌──────────────────────┐  a cada 60 s  ┌──────────┐
│ Thread de hooks     │ ────────▶ │ Thread agregadora    │ ────────────▶ │  SQLite  │
│ WH_KEYBOARD_LL      │  eventos  │ HashMaps em memória  │   1 transação │  (WAL)   │
│ WH_MOUSE_LL         │  pequenos │ + app em foco        │               └────▲─────┘
│ + GetMessage loop   │           └──────────▲───────────┘                    │ leitura
└─────────────────────┘                      │ "flush agora"                  │
                                  ┌──────────┴───────────┐                    │
                                  │ Thread UI (NWG)      │ ───────────────────┘
                                  │ bandeja + janela     │
                                  └──────────────────────┘
```

Regras importantes:

1. **O callback do hook não faz trabalho nenhum.** Lê os campos, envia um evento pelo canal e
   devolve `CallNextHookEx`. Se demorar mais do que o `LowLevelHooksTimeout`, o Windows retira
   o hook sem avisar.
2. **Os hooks ficam numa thread própria**, com o seu `GetMessageW`. Assim, quando a UI estiver
   a desenhar ou a fazer queries, os hooks não ficam bloqueados.
3. **A UI lê sempre do SQLite.** Quando abre a janela ou muda o período, pede primeiro um
   "flush agora" ao agregador para mostrar dados atualizados.
4. **Os movimentos do rato não são guardados um a um.** O agregador soma só a distância.
5. DPI per-monitor v2 declarado no manifest (`res/app.manifest`), para a UI e os retângulos
   dos monitores estarem em píxeis reais. O `pt` dos hooks de rato já vem sempre em píxeis
   físicos.

## Interface

Uma janela só, com quatro botões no topo (**Teclado**, **Rato**, **Atividade** e
**Aplicações**) que trocam a vista. Todas as vistas têm a mesma disposição: o visual
(heatmap, grelha ou lista) à esquerda e o painel **Estatística** à direita.

```
┌─ KeyStats ─────────────────────────────────────────────────[_][□][X]┐
│ [■Teclado■][ Rato ][ Atividade ][ Aplicações ]   Período: [Hoje ▼]   │
│                                                                      │
│  ┌──────────────────────────────────────┐   ┌─ Estatística ────────┐ │
│  │ [Esc][F1][F2] ...                    │   │ Total:  42 318       │ │
│  │ [\][1][2][3][4][5][6][7][8][9][0]... │   │ WPM:    61 (pico 94) │ │
│  │ [Tab][Q][W][E][R][T][Y][U][I][O]...  │   │ Backspace: 6.2 %     │ │
│  │ [Caps][A][S][D][F][G][H][J][K][L]... │   │                      │ │
│  │ [⇧][<][Z][X][C][V][B][N][M]...       │   │ Tecla   Cont.    %   │ │
│  │ [Ctrl][Win][Alt][ Espaço ][AltGr]... │   │ Espaço  12 403 14.2  │ │
│  │                    heatmap (GDI)     │   │ E        8 911 10.1  │ │
│  └──────────────────────────────────────┘   │ ...                  │ │
│                                             └──────────────────────┘ │
└──────────────────────────────────────────────────────────────────────┘
```

- **Botões de vista:** `BS_AUTORADIOBUTTON | BS_PUSHLIKE`, para o botão ativo ficar carregado.
- **Período:** um combo pequeno ao lado dos botões (Hoje / 7 dias / 30 dias / Sempre).
- **Redimensionar:** o visual da esquerda estica e o painel Estatística tem largura fixa (~300 px).
- **Clicar numa tecla do heatmap** mostra no painel os detalhes dessa tecla: contagem, % do
  total e a hora do dia em que é mais usada. Clicar fora volta ao resumo.

**Painel Estatística (Teclado):** total de teclas, WPM médio e de pico, taxa de Backspace,
ListView com as 10 teclas mais usadas e ListView com os atalhos mais usados.

**Painel Estatística (Rato):** cliques por botão, distância em metros, scroll e filtro de botão
para o heatmap.

**Vista Atividade:** à esquerda, uma grelha 7×24 (dia da semana × hora) com intensidade. No
painel: tempo ativo, primeira/última atividade do dia, maior sessão sem pausas e tempo AFK.

**Vista Aplicações:** à esquerda, uma ListView ordenável (`.exe`, tempo ativo, % do tempo,
teclas, cliques). No painel: os detalhes da app selecionada. As teclas e as horas não são
guardadas por app, só os totais por dia, por isso não há "teclas mais usadas nela".

## Decisões técnicas

- **Identificador da tecla = scan code + bit "extended"**, não o VK. O scan code é a posição
  física, por isso o heatmap fica certo seja qual for o layout ativo. O VK só serve para
  mostrar nomes e detetar atalhos.
- **Ignorar auto-repeat:** dentro do hook, `GetAsyncKeyState` ainda devolve o estado
  *anterior* ao evento. Se a tecla já está em baixo, é repetição. Os modificadores (Ctrl, Alt,
  Shift, Win, AltGr) são lidos da mesma forma e seguem no evento. Os key-ups não são usados,
  por isso nada fica "preso" quando se perdem (Win+L, janelas de admin).
- **AltGr:** o LCtrl falso que o AltGr gera (scan code 0x21D) é ignorado. Com AltGr em baixo
  não há atalho: é um caráter (@, €, {).
- **Eventos injetados** (`LLKHF_INJECTED` / `LLMHF_INJECTED`, vindos de AutoHotkey, remote
  desktop, etc.): ignorados por omissão, com opção para os contar.
- **App em foco:** `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` → PID → `QueryFullProcessImageNameW`
  → só o nome do `.exe`. Cache por PID.
- **Heatmap dos cliques:** grelha de 16×16 px em coordenadas do ecrã virtual. Os contornos
  são os dos monitores ligados **agora** (`EnumDisplayMonitors` ao abrir a vista e em
  `WM_DISPLAYCHANGE`). A tabela `monitors` existe mas não é usada. Cliques de uma configuração
  antiga que caiam fora dos monitores atuais aparecem à mesma e contam como "Fora dos
  monitores atuais".
- **Distância em metros:** mm/px do monitor principal (`GetDeviceCaps(HORZSIZE / HORZRES)`,
  que vem do EDID), com 96 DPI como reserva. A distância só é guardada em píxeis, por isso
  com monitores de densidades diferentes o valor é aproximado.
- **Escrita com UPSERT:**
  `INSERT ... ON CONFLICT DO UPDATE SET count = count + excluded.count`.
- **Desligar o PC:** flush em `WM_QUERYENDSESSION`/`WM_ENDSESSION` e ao sair pela bandeja.
- **Instância única:** mutex com nome (`Local\KeyStats`).
- **Arranque automático:** valor em `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`,
  ligado e desligado no menu da bandeja.
- **Sem consola:** `#![windows_subsystem = "windows"]` (exceto com a flag `--debug`).
- **Lista de exclusão:** por omissão `keepass.exe`, `keepassxc.exe`, `1password.exe` e
  `bitwarden.exe` (setting `excluded_apps`). Enquanto uma destas apps estiver em foco, as teclas
  não contam em lado nenhum. Os cliques e o tempo ativo contam.
- **Tempo ativo por app:** o intervalo entre dois inputs seguidos (teclas, rato, roda) conta
  para a app em foco, desde que seja ≤ 2 min. Pausas maiores são AFK. Quando muda a app em
  foco, o tempo até à troca fica com a app anterior.

## Esquema da base de dados

```sql
-- hour_ts = início da hora em Unix time (UTC); o fuso horário é aplicado na UI
CREATE TABLE key_counts   (hour_ts INTEGER, scancode INTEGER, count INTEGER,
                           PRIMARY KEY (hour_ts, scancode));
CREATE TABLE shortcuts    (hour_ts INTEGER, combo TEXT, count INTEGER,      -- "Ctrl+C"
                           PRIMARY KEY (hour_ts, combo));
CREATE TABLE click_bins   (day INTEGER, button INTEGER, bx INTEGER, by INTEGER, count INTEGER,
                           PRIMARY KEY (day, button, bx, by));
CREATE TABLE mouse_stats  (hour_ts INTEGER PRIMARY KEY, distance_px REAL, scroll_ticks REAL,
                           left INTEGER, right INTEGER, middle INTEGER, x1 INTEGER, x2 INTEGER);
CREATE TABLE activity     (minute_ts INTEGER PRIMARY KEY, keys INTEGER, chars INTEGER,
                           backspaces INTEGER, clicks INTEGER);   -- para WPM, AFK e o heatmap hora×dia
                           -- (uma linha por minuto com qualquer input, mesmo só rato: pode ter tudo a 0)
CREATE TABLE app_stats    (day INTEGER, exe TEXT, keys INTEGER, clicks INTEGER, active_ms INTEGER,
                           PRIMARY KEY (day, exe));
CREATE TABLE monitors     (id INTEGER PRIMARY KEY, left INTEGER, top INTEGER,
                           right INTEGER, bottom INTEGER, seen_at INTEGER);
CREATE TABLE settings     (key TEXT PRIMARY KEY, value TEXT);
```

Estimativa: alguns MB por ano.

## Estrutura do código

```
KeyStats/
  Cargo.toml
  build.rs              → embeber o manifest (Common Controls v6, DPI) e o ícone
  res/                  → app.ico, app.manifest
  src/
    main.rs             → arranque, instância única, DPI, ligar threads
    hooks.rs            → hooks LL de teclado/rato + loop de mensagens
    foreground.rs       → app em foco via WinEventHook
    aggregator.rs       → contadores em memória, flush periódico, comandos
    db.rs               → esquema, migrações, UPSERTs, queries para a UI
    autostart.rs        → chave Run no registo
    tray.rs             → ícone e menu da bandeja, janela invisível (fim de sessão)
    icon.rs             → ícone desenhado em código (azul / cinzento em pausa) e o .ico do .exe
    win.rs              → utilitários Win32 (strings UTF-16, MessageBox, instância única)
    ui/
      mod.rs            → janela principal: botões de vista, período, layout, DPI, refresh
      canvas.rs         → área do visual (GDI com double buffering)
      list.rs           → ListView em modo relatório (painel e tabelas)
      format.rs         → números à portuguesa (42 318, 6,2 %, 3 h 05 min)
      options.rs        → janela de opções
      export.rs         → exportar a vista atual para CSV
      draw.rs           → texto, legenda e tooltip partilhados pelos heatmaps
      heat.rs           → escala de cores
      keyboard_view.rs  → heatmap do teclado + linhas do painel
      layout_pt.rs      → teclado PT-PT ISO: (scancode, legenda, x, y, largura, altura)
      monitors.rs       → monitores ligados e mm por píxel
      mouse_view.rs     → heatmap dos cliques + linhas do painel
      activity_view.rs  → grelha 7×24 + sessões + linhas do painel
      apps_view.rs      → lista ordenável das aplicações + linhas do painel
```

## Fases

Cada fase acaba com algo que funciona e se pode testar.

### Fase 0 — Setup ✅
- `cargo init`, dependências, `build.rs` que embebe o manifest pelo linker
  (`/MANIFEST:EMBED /MANIFESTINPUT`), perfil de release
  (`lto = true`, `opt-level = "s"`, `strip = true`, `panic = "abort"`).
- O ícone fica para a fase 9. Até agora não foi precisa nenhuma exclusão no Defender.
- Builds de debug têm consola; os de release não (`windows_subsystem` só em release).
- Nota: o Rust não está no PATH. Usar
  `C:\Users\Daniel\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin\cargo.exe`
  ou acrescentar essa pasta ao PATH.

### Fase 1 — Recolha (modo `--debug`) ✅
- `hooks.rs`: thread de hooks, `KeyDown` com scan code + extended, repetição e modificadores.
  Rato: move, botões (incluindo X1/X2) e roda. Filtro de injetados (`--count-injected`).
- `aggregator.rs`: `Delta` com teclas/hora, atalhos/hora, cliques/dia em células de 16 px,
  rato/hora e atividade/minuto. Imprime um resumo a cada 5 s com `--debug`.
- 8 testes unitários (repetição, atalhos, AltGr, caracteres/backspace, distância, células, roda).
- **Verificado:** teclas injetadas contadas certas (incluindo a repetição contada uma vez e
  `Ctrl+F24`), injetados ignorados sem a flag, e teclado e rato reais apanhados.
  Release: 227 KB, 1 MB privado / 5,7 MB working set, ~0,5 % de um core com o rato em
  movimento constante.
- Por fazer: com o rato a mexer, o `TimeKey::now()` corre em cada evento. Se o CPU incomodar,
  pode passar a ser calculado uma vez por lote.

### Fase 2 — Persistência ✅
- `db.rs`: esquema (versão em `PRAGMA user_version`), WAL + `synchronous = NORMAL`, UPSERTs
  numa só transação. Se a escrita falhar, o `Delta` fica em memória para a próxima tentativa.
- Flush a cada 60 s e ao sair. Ao fechar a consola, o handler espera até ~4 s pelo flush final.
- `foreground.rs` + `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` na thread dos hooks. O nome do
  `.exe` é resolvido no agregador, não no callback.
- Lista de exclusão e tempo ativo por app (ver Decisões técnicas).
- `--db <caminho>` para usar outra base de dados (testes).
- 15 testes unitários (11 do agregador, 4 do `db.rs`).
- **Verificado:** release com uma base de dados de teste: depois do flush dos 60 s, as teclas
  injetadas, o atalho e os cliques reais batem certo entre `key_counts`, `mouse_stats`,
  `activity`, `click_bins` e `app_stats`. O `.exe` tem agora 1,37 MB (SQLite embebido) e usa
  1,1 MB de RAM privada.
- Para inspecionar a base de dados real: `sqlite3 %LOCALAPPDATA%\KeyStats\stats.db`.

### Fase 3 — Bandeja ✅ (falta o teste de um dia)
- `tray.rs`: ícone com o menu Abrir · Pausar recolha · Arrancar com o Windows · Sair.
- A janela invisível é de topo (não "message-only"), para receber:
  - `WM_ENDSESSION`: para a recolha e faz o flush antes de o Windows terminar o processo;
  - `TaskbarCreated`: volta a pôr o ícone se o Explorer reiniciar ou arrancar depois de nós.
- `icon.rs`: ícone desenhado em código, numa grelha de píxeis inteiros (nítido a 16/20/24/32 px),
  azul a recolher e cinzento em pausa. A dica muda para "em pausa".
- Pausa: os hooks continuam instalados, mas não enviam nada. Ao pausar e retomar, o
  intervalo não conta como tempo ativo (`Msg::ResetIdle`).
- `autostart.rs`: valor `KeyStats` em `HKCU\...\Run` com o caminho do `.exe` atual.
- Instância única: mutex `Local\KeyStats` (ignorado com `--db`). Uma segunda instância
  mostra um aviso e sai.
- Ctrl+C na consola de debug passa pela mesma saída que "Sair".
- 19 testes (+ instância única, ícone e registo; os dois últimos com `--ignored`).
- **Verificado:** `WM_ENDSESSION` faz o flush em 10 ms e o pedido de saída termina com
  código 0. Nos dois casos as teclas ficam na base de dados sem esperar pelos 60 s.
  Release: 1,38 MB, 1,7 MB de RAM privada (11 MB de working set, quase tudo DLLs
  partilhadas do sistema por causa da janela e do ícone).
- Por testar à mão: o menu (pausa, arranque automático), o ícone na bandeja real e um dia
  inteiro a correr, incluindo reiniciar o PC.
- Nota: o Windows 11 põe ícones novos no menu de ícones ocultos (^). Para o ter sempre
  visível, arrasta-o para a barra.

### Fase 4 — Janela base ✅
- Janela principal com os quatro botões de vista, o combo de período (Hoje / 7 dias /
  30 dias / Sempre), a área do visual (por agora diz o que vai mostrar) e o painel Estatística.
- O painel já mostra os totais do período: teclas, caracteres, backspace (%), cliques,
  scroll, distância do rato em px e tempo ativo. Nas fases seguintes cada vista mostra as
  suas próprias linhas.
- Ao abrir, ao mudar de período e a cada 60 s, a janela pede um flush ao agregador
  (`Msg::Flush`, espera no máximo 0,5 s) e lê com uma ligação própria (WAL).
- Períodos por meia-noite local, calculados pelo SQLite (`'localtime', 'start of day'`).
- Layout ao redimensionar (o visual estica e o painel tem 300 px), tamanho mínimo, fonte do
  sistema e `WM_DPICHANGED` (mudar de monitor com outra escala). Tab e setas funcionam
  (`IsDialogMessageW`).
- O X **destrói** a janela (fonte, controlos, ligação à base de dados) e a app continua na
  bandeja. A vista e o período mantêm-se ao reabrir.
- Bandeja: clique esquerdo abre a janela, direito mostra o menu, e "Abrir" é a opção por
  omissão. Abrir o `.exe` uma segunda vez abre a janela da instância que já corre.
- 22 testes (+ períodos, resumo e formatação).
- **Verificado** (release, capturas com `PrintWindow`): os botões mudam a vista, o período
  muda os números, as teclas injetadas aparecem logo ao abrir (flush a pedido) e a vista e o
  período mantêm-se ao reabrir. **20 aberturas sem fugas:** GDI 21 e USER 18 iguais do
  1.º ao 20.º ciclo, memória privada de 2,27 para 2,36 MB. A segunda instância abre a janela
  e termina. `.exe` com 1,40 MB.

### Fase 5 — Vista Teclado ✅ (falta testar o tooltip à mão)
- `layout_pt.rs`: teclado PT-PT ISO de 105 teclas, com o numérico e o Enter em L.
  Identificado por scan code, testado (sem sobreposições, hit test).
- `heat.rs`: escala **sequencial de um só tom** (rampa azul 100→700 do guia de dataviz), com
  0 usos num cinzento neutro. O texto escolhe escuro ou branco pelo contraste (WCAG).
  Escala logarítmica por omissão (sem ela, o Espaço deixa tudo o resto quase branco) e uma
  caixa "Escala logarítmica" na barra de cima, visível só nas vistas com heatmap.
- `keyboard_view.rs`:
  - heatmap com o nome e a contagem compacta ("2,5 mil") em cada tecla. O número só aparece
    com teclas de ≥ 34 px e o texto todo desaparece abaixo de 24 px;
  - legenda com "Sem uso", a barra da escala (1 · meio · máximo) e o tipo de escala;
  - tooltip ao passar o rato ("E · 2 520 (8,9 %)") e contorno na tecla debaixo do rato;
  - clicar numa tecla seleciona-a (contorno grosso); clicar outra vez ou fora limpa a seleção.
- Painel com grupos (ListView em group view):
  - **Tecla selecionada:** contagem, % do total, posição ("3.ª de 54"), hora com mais uso;
  - **Resumo:** teclas, caracteres, WPM médio, WPM de pico, backspace por caráter;
  - **Teclas mais usadas** (10) e **Atalhos mais usados** (10).
- WPM: 5 caracteres = 1 palavra. O médio usa só minutos "a escrever" (≥ 25 caracteres) e o
  de pico é o melhor minuto.
- Janela: abre com 1240×720 (limitado a 90 % da área de trabalho) e tem mínimo de 880×480.
  O painel passou a ter um título simples em vez de groupbox (a moldura deixava restos ao
  encolher). A classe da janela tem `CS_HREDRAW | CS_VREDRAW`.
- 30 testes (+ layout, escala de cores, consultas do teclado, formato compacto).
- **Verificado** com dados sintéticos (frequências do português, 28 mil teclas) e capturas:
  as cores batem com a tabela (Espaço a mais escura, E com 2 520 e 8,9 %, 3.ª), o clique
  seleciona e mostra os detalhes, a escala linear funciona, e no tamanho mínimo não há
  restos nem sobreposições.
- Por testar à mão: o tooltip e o contorno ao passar o rato (não dá para simular sem mexer
  no teu cursor) e o redimensionar ao vivo.

### Fase 6 — Vista Rato ✅ (falta testar o tooltip à mão)
- `mouse_view.rs`: os monitores aparecem como retângulos neutros com o nome ("Monitor 1
  (principal)") e a mancha dos cliques fica por cima.
  - A grelha de 16 px cobre os monitores e todos os cliques. Leva blur de caixa (raio 2,
    duas passagens ≈ gaussiana), normalizado para um clique isolado valer 1.
  - Desenho: cada píxel amostra a grelha com interpolação bilinear num DIB de 32 bits,
    aplicado com `AlphaBlend`. A cor é a mesma rampa azul, e o alfa entra suavemente a partir
    de 0,15 cliques por célula, para não haver bordas duras.
  - Legenda "menos → mais cliques". A densidade suavizada não é uma contagem, por isso a
    legenda não tem números.
  - Tooltip com os cliques reais numa zona de 48×48 px à volta do rato.
- Filtro "Botões:" na barra de cima (Todos / Esquerdo / Direito / Meio / Laterais), só
  visível na vista Rato. Muda a mancha e a divisão por monitor sem voltar a ler a base de
  dados. A escala logarítmica também se aplica aqui.
- Painel: **Resumo** (cliques, distância em metros, scroll), **Cliques por botão** (com %) e
  **Por monitor** (do filtro atual, mais "Fora dos monitores atuais" se houver).
- O resumo das outras vistas também passou a mostrar a distância em metros.
- `draw.rs`: a legenda, o tooltip e o texto passaram a ser partilhados com a vista Teclado.
- Largura mínima da janela: 1040 px (para o filtro de botões caber).
- 37 testes (+ blur, amostragem, limites, alfa pré-multiplicado, consultas, monitores reais).
- **Verificado** com cerca de 4 mil cliques sintéticos em zonas típicas (barra de tarefas,
  separadores, botão de fechar, conteúdo). As capturas mostram as manchas nos sítios certos,
  e o filtro "Direito" mostra só esses cliques (260, 100 % no monitor 1). A distância bate
  com 0,233 mm/px (27" a 2560×1440).
- Por testar à mão: o tooltip, e um segundo monitor ligado (só há um aqui).

### Fase 7 — Vista Atividade ✅ (falta testar o tooltip à mão)
- **Minuto ativo = qualquer input**, incluindo só mexer o rato ou fazer scroll. O agregador
  passou a criar a linha do minuto em `activity` em qualquer evento. Os dados gravados antes
  desta fase só têm minutos com teclas ou cliques.
- `activity_view.rs`:
  - grelha 7×24: segunda a domingo × 0h–23h, com os minutos ativos de cada célula somados no
    período. Usa a mesma rampa azul em escala linear (os valores não têm a distorção das
    teclas) e cinzento para "sem atividade";
  - a hora atual tem contorno grosso, para orientar, e a célula debaixo do rato contorno
    fino; tooltip "Terça, 14:00–15:00 · 3 h 05 min ativos";
  - legenda "1 min · meio · máximo".
- **Sessões:** minutos ativos seguidos, em que uma pausa de mais de 5 min começa uma nova
  sessão.
- Painel:
  - **Hoje:** primeira e última atividade, tempo ativo, sessões, maior sessão (com a hora) e
    minutos sem input entre a primeira e a última atividade;
  - **Resumo do período:** tempo ativo, minutos com atividade, dias com atividade, média por
    dia ativo, maior sessão (com a data), dia da semana mais ativo e hora mais ativa.
- Horas e dias locais calculados pelo SQLite (`strftime(..., 'localtime')`).
- 41 testes (+ sessões, consultas da atividade, minuto ativo só com rato).
- **Verificado** com 4 semanas sintéticas (cerca de 10 mil minutos, com padrão de dias úteis,
  sábado e domingo): a grelha mostra o padrão certo, e os totais batem (150 h 16 min,
  28 dias, média de 5 h 22 min). "Hoje" mostra só a linha de hoje. Minutos reais só com
  movimento do rato apareceram durante o teste.

### Fase 8 — Vista Aplicações ✅ (falta testar a ordenação à mão)
- Uma segunda ListView ocupa o lugar da área do visual (que fica escondida nesta vista).
  - Colunas: Aplicação, Tempo ativo, % do tempo, Teclas e Cliques.
  - **Ordenação:** clicar num cabeçalho ordena por essa coluna, e clicar outra vez inverte.
    Os números começam do maior e o nome de A a Z. A seta aparece no cabeçalho.
  - Os empates desempatam pelo nome. A ordem e a app selecionada mantêm-se ao mudar de
    período.
- Painel:
  - **app selecionada:** tempo ativo, % do total, teclas, cliques, teclas e cliques por
    minuto, dias em que foi usada, média por dia, último dia e dia com mais uso;
  - nas apps da lista de exclusão, as teclas aparecem como "não contadas" (0 não quer dizer
    que não escreveste);
  - **Resumo:** apps usadas, tempo ativo total e a mais usada.
- "(nenhuma)" aparece como "(sem janela em foco)" (ambiente de trabalho, ecrã de bloqueio).
- `list.rs`: lista sem grupos, seleção, seta de ordenação e larguras por pesos.
  `WM_NOTIFY` (`LVN_COLUMNCLICK`, `LVN_ITEMCHANGED`) com as notificações ignoradas enquanto
  a lista é preenchida.
- Com as quatro vistas feitas, o resumo genérico (`Db::summary`) e o texto provisório da área
  do visual foram removidos.
- 45 testes (+ consultas das apps, ordenação, formato de datas).
- **Verificado** com 30 dias sintéticos de 8 apps: a lista vem ordenada por tempo com a seta,
  e selecionar com ↓ mostra os detalhes certos (60,0 teclas/min e 2,0 cliques/min no
  `code.exe`, iguais aos gerados). O clique no cabeçalho não dá para simular de outro
  processo, mas a ordenação tem teste unitário.

### Fase 9 — Acabamentos ✅
- **Opções** (`options.rs`), a partir do botão por baixo do painel ou do menu da bandeja:
  - arranque com o Windows, input gerado por programas, lista de exclusão (uma app por linha,
    normalizada para minúsculas e sem repetidos) e "Apagar todos os dados…" (com
    confirmação);
  - aplicam-se logo: `hooks::set_count_injected`, `Msg::SetExcluded` (também à app em foco),
    e o input injetado passou a ser guardado (`count_injected`), além do `--count-injected`;
  - apagar é feito pelo agregador (`Msg::DeleteAll`), que também limpa a memória, e faz
    `VACUUM`. As opções ficam;
  - a janela principal fica desativada enquanto as opções estão abertas; Tab, Enter e Esc
    funcionam (`IsDialogMessageW` para as duas janelas).
- **Exportar CSV** (`export.rs`): a vista atual no período escolhido. Usa `;`, vírgula decimal
  e UTF-8 com BOM (Excel em português), com o diálogo de guardar do Windows e um nome
  sugerido (`keystats-teclado-30-dias-2026-12-07.csv`).
- **Diálogos modais e sair:** "Sair" com o diálogo de guardar ou uma MessageBox abertos fica
  pendente até fecharem (`ui::modal`). Antes crashava: a janela principal era destruída
  com o diálogo a correr dentro do `WM_COMMAND` dela. Os dados para exportar também são lidos
  antes de o diálogo abrir, para a ligação à base de dados não ficar emprestada durante ele.
- **Ícone e versão no .exe:** `res/app.ico` (8 tamanhos de 16 a 256 px, gerado do mesmo
  desenho por `cargo test write_app_icon -- --ignored`) e `VERSIONINFO` (a "Descrição"
  KeyStats é o nome que aparece no Gestor de Tarefas), compilados com `embed-resource`.
- `busy_timeout` de 3 s nas ligações: a da janela e a do agregador já não falham se
  escreverem ao mesmo tempo.
- README com uso, privacidade, opções, CSV, compilação e limitações.
- 52 testes (+ CSV, exportação das 4 vistas, definições, apagar, lista de apps, ícone).
- **Verificado** (release, de ponta a ponta):
  - opções guardadas e aplicadas: as F24 injetadas passaram a contar sem reiniciar;
  - CSV exportado com BOM, `;` e vírgula decimal;
  - "Apagar" pôs as F24 a 0 e manteve as opções;
  - sair com as opções abertas, e com o diálogo de guardar aberto (depois de ele fechar),
    termina com código 0.
  - `.exe` com 1,85 MB.

## Ideias para depois

- Bigramas para estimar o esforço dos dedos e comparar layouts (Colemak, Dvorak)
- Equilíbrio entre a mão esquerda e a direita
- Distância percorrida pelos dedos
- Resumo semanal numa notificação da bandeja
- Instalador `.msi` (WiX ou `cargo-wix`)

## Riscos conhecidos

| Risco | Mitigação |
|---|---|
| O antivírus marca o `.exe` como keylogger | Exclusão da pasta. Mais tarde, assinar o executável. |
| Sem input quando a janela em foco é de administrador (UIPI) | Aceitar a lacuna, ou arrancar elevado via Agendador de Tarefas |
| O hook é retirado por timeout | O callback só envia para o canal. Testar com a UI bloqueada (fase 1). |
| O NWG tem pouca manutenção | É estável. Se for preciso, trocar por `winsafe`, que é igual em conceito. |
| Coordenadas erradas com escala ≠ 100% | DPI per-monitor v2 desde o arranque |
