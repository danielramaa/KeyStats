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
| Interface | crate `native-windows-gui` (NWG) ou Win32 direto: decidir na fase 4. A bandeja funciona com qualquer das duas. |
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

**Vista Aplicações:** à esquerda, uma ListView ordenável (`.exe`, tempo ativo, teclas, cliques).
No painel: os detalhes da app selecionada, como as horas em que é mais usada e as teclas mais
usadas nela.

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
- **Heatmap dos cliques:** grelha de 16×16 px em coordenadas do ecrã virtual. A configuração
  dos monitores (`EnumDisplayMonitors`) é guardada para desenhar os contornos.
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
    icon.rs             → ícone desenhado em código (azul / cinzento em pausa)
    win.rs              → utilitários Win32 (strings UTF-16, MessageBox, instância única)
    ui/
      mod.rs            → janela principal, botões de vista, combo de período, layout
      tray.rs           → ícone e menu da bandeja
      keyboard_view.rs  → heatmap do teclado + painel Estatística
      mouse_view.rs     → heatmap do ecrã + painel Estatística
      activity_view.rs  → grelha 7×24 + painel Estatística
      apps_view.rs      → lista de aplicações + painel Estatística
      stats_panel.rs    → painel da direita (labels + ListViews), partilhado pelas vistas
      heat.rs           → escala de cores e utilitários GDI
      layout_pt.rs      → teclado PT-PT ISO: (scancode, legenda, x, y, largura, altura)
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
- `tray.rs`: ícone com o menu Abrir (desativado até à fase 4) · Pausar recolha · Arrancar com
  o Windows · Sair. Por agora, os cliques esquerdo e direito abrem os dois o menu.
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

### Fase 4 — Janela base
- Janela principal com os quatro botões de vista, o combo de período, uma área de visual vazia
  e o painel Estatística vazio (ver [Interface](#interface)).
- Layout ao redimensionar: o visual estica e o painel tem largura fixa.
- O X esconde a janela e só "Sair" na bandeja termina a app.
- **Pronto quando:** trocar entre as vistas funciona, e abrir e fechar a janela 20 vezes
  não faz a memória crescer.

### Fase 5 — Vista Teclado
- `layout_pt.rs` com o teclado PT-PT completo (incluindo o numérico).
- Heatmap em GDI com escala de cor (frio → quente) e escala logarítmica opcional.
- Painel: total, WPM médio e de pico (5 caracteres = 1 palavra, só minutos ativos), taxa de
  Backspace, top 10 teclas e top atalhos.
- Clicar numa tecla mostra os detalhes dela no painel.
- **Pronto quando:** o heatmap bate certo com a tabela e redimensiona sem tremer.

### Fase 6 — Vista Rato
- Heatmap dos cliques sobre os contornos dos monitores, com blur simples sobre a grelha.
- Painel: filtro por botão (esquerdo / direito / meio / todos), distância em metros
  (a partir do DPI do monitor), scroll e cliques por botão.

### Fase 7 — Vista Atividade
- Grelha de 7×24 (dia da semana × hora) com intensidade, desenhada em GDI.
- Painel: tempo ativo, primeira/última atividade do dia, maior sessão sem pausas e tempo AFK
  (minutos sem input).

### Fase 8 — Vista Aplicações
- ListView ordenável com o nome do `.exe`, tempo ativo, teclas e cliques.
- Painel com os detalhes da app selecionada.

### Fase 9 — Acabamentos
- Exportar CSV (do período escolhido).
- Janela de opções: lista de exclusão, contar eventos injetados, apagar dados.
- Ícone final e README.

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
