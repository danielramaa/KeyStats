# KeyStats

Estatísticas de teclado e rato para Windows. Corre na bandeja o dia todo, gasta quase nada
(cerca de 2 MB de RAM e ~0 % de CPU) e mostra numa janela:

- **Teclado:** heatmap do teclado PT-PT, teclas e atalhos mais usados, WPM e backspace.
- **Rato:** mancha dos cliques no ecrã (por cima dos monitores), distância em metros, scroll e
  cliques por botão e por monitor.
- **Atividade:** grelha dia da semana × hora com os minutos de uso, sessões e tempo AFK.
- **Aplicações:** tempo ativo, teclas e cliques por programa.

Tudo por período (hoje, 7 dias, 30 dias, sempre) e exportável para CSV.

## Privacidade

O KeyStats **nunca guarda o que escreves**: só contagens agregadas ("a tecla E foi carregada
40 vezes entre as 14h e as 15h"). Não guarda a ordem das teclas, títulos de janelas, nem
conteúdo. Das aplicações guarda só o nome do `.exe`.

- Enquanto uma aplicação da **lista de exclusão** está em foco (por omissão, KeePass,
  KeePassXC, 1Password e Bitwarden), as teclas não contam em lado nenhum.
- Os dados ficam só no teu PC, em `%LOCALAPPDATA%\KeyStats\stats.db`, e podem ser apagados
  nas Opções.

## Usar

1. Compila (ver abaixo) ou usa o `keystats.exe` já compilado.
2. Copia-o para uma pasta fixa, por exemplo `%LOCALAPPDATA%\Programs\KeyStats\`. O arranque
   automático guarda o caminho do `.exe`, por isso convém que ele não mude de sítio.
3. Abre-o. Aparece um ícone de teclado azul na bandeja (no Windows 11 pode ficar escondido na
   seta ^; arrasta-o para a barra para o ver sempre).

Na bandeja:

- **clique esquerdo** abre a janela;
- **clique direito** mostra o menu: Abrir · Pausar recolha · Arrancar com o Windows ·
  Opções… · Sair.

Na janela, os botões de cima trocam a vista e o combo escolhe o período. Passa o rato por
cima dos heatmaps para ver valores; no teclado, clica numa tecla para ver os detalhes dela.

- **Fechar a janela** (X) não fecha a app: continua a recolher na bandeja. Para sair usa
  "Sair" no menu.
- Abrir o `.exe` outra vez abre a janela da instância que já está a correr.

### Opções

- **Arrancar com o Windows**: o mesmo que no menu da bandeja.
- **Contar também input gerado por programas**: por omissão, o input de AutoHotkey,
  `SendInput`, ambiente de trabalho remoto, etc. é ignorado.
- **Aplicações excluídas**: uma por linha, só o nome do `.exe`. Nestas apps as teclas não
  contam (os cliques e o tempo contam).
- **Apagar todos os dados**: apaga as estatísticas. As opções ficam.

As alterações aplicam-se logo, sem reiniciar.

### Exportar CSV

"Exportar CSV…" exporta **a vista atual no período escolhido**:

| Vista | Colunas |
|---|---|
| Teclado | tecla, scan code, contagem, % do total |
| Rato | botão, X e Y (canto da célula de 16 px), cliques |
| Atividade | dia, hora, minutos ativos |
| Aplicações | aplicação, tempo ativo (min), teclas, cliques, dias, último dia |

O ficheiro usa `;` e vírgula decimal, em UTF-8 com BOM, para abrir diretamente no Excel em
português.

## Compilar

Requisitos:

- Rust estável, alvo `x86_64-pc-windows-msvc`;
- Visual Studio Build Tools com o Windows SDK (o `rc.exe` é usado para o ícone e a versão).

```bash
cargo build --release
```

O executável fica em `target\release\keystats.exe`, com cerca de 1,8 MB. O SQLite vem
embebido, por isso não precisa de mais nada.

### Opções da linha de comandos

| Opção | O que faz |
|---|---|
| `--debug` | abre uma consola e imprime um resumo a cada 5 s (Ctrl+C sai) |
| `--count-injected` | conta input gerado por programas (como a opção nas Opções) |
| `--db <caminho>` | usa outra base de dados; ignora a instância única (útil para testes) |

### Testes

```bash
cargo test
```

Há três testes ignorados por omissão porque escrevem fora da memória:

- `enable_then_disable` mexe no registo (com um nome de teste, que apaga no fim);
- `dump_icons` escreve imagens do ícone (`KEYSTATS_ICON_DUMP=<pasta>`);
- `write_app_icon` regenera `res/app.ico`.

```bash
cargo test -- --ignored
```

## Ver os dados à mão

A base de dados é SQLite normal:

```bash
sqlite3 %LOCALAPPDATA%\KeyStats\stats.db "SELECT exe, active_ms / 60000 AS minutos FROM app_stats ORDER BY active_ms DESC LIMIT 10"
```

As tabelas estão descritas no [PLANO.md](PLANO.md#esquema-da-base-de-dados).

## Limitações

- **Janelas de administrador**: o Windows não deixa uma app normal ver o input enviado para
  janelas elevadas (Gestor de Tarefas, instaladores). Esse input não é contado.
- **Antivírus**: tecnicamente isto é um keylogger, por isso alguns antivírus podem queixar-se.
  Se acontecer, adiciona uma exclusão para o `.exe`.
- **Distância do rato**: é convertida com o tamanho de píxel do monitor principal; com
  monitores de densidades diferentes o valor em metros é aproximado.
- **Por aplicação** guardam-se os totais por dia (tempo, teclas, cliques), não que teclas nem
  a que horas.
- Ao desligar o PC de repente perdem-se no máximo os últimos 60 s (a gravação é por lotes);
  ao desligar normalmente não se perde nada.

## Como está feito

Rust com Win32 direto (`windows-sys`), sem frameworks de UI: hooks de baixo nível numa thread,
um agregador que grava em SQLite a cada 60 s noutra, e a bandeja e a janela (GDI e controlos
nativos) na thread principal. As decisões e o estado de cada fase estão no
[PLANO.md](PLANO.md).
