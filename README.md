# Assistência Remota

Ver e controlar outro computador com Windows 10 ou 11 por um link, com atraso baixo o bastante para jogar.

## Usar

1. Rode `Instalar-AssistenciaRemota.exe`, da [última versão](https://github.com/joenesbotelho-pixel/assistencia-remota/releases/latest), nos dois computadores. Não pede administrador nem precisa de mais nada.
2. Em quem será visto: **Compartilhar esta tela**, copie o link e mande.
3. Em quem vai ver: **Acessar outro computador**, cole o link e conecte.
4. Quem compartilha clica em **Aceitar**.

A tela remota abre em tela cheia. Leve o mouse ao alto, no meio, para ver os controles. Pelo teclado: `Ctrl+Alt+Enter` tela cheia, `Ctrl+Alt+M` modo do mouse, `Ctrl+Alt+N` outro monitor, `Ctrl+Alt+Q` sair.
Quando a pessoa do outro lado mexe o mouse, o ponteiro dela aparece por cima da imagem. No modo automático, o mouse vira "mira" quando um jogo esconde o ponteiro.

O app procura versão nova no GitHub ao abrir e só instala se você clicar. Use a mesma versão nos dois computadores.

## Como funciona

| Arquivo | O que faz |
| --- | --- |
| `video/` | Captura (DXGI), codificação e decodificação com FFmpeg, na placa ou no processador |
| `tunnel.rs` | Protocolo de vídeo: pedaços de reparo, reenvio só do que falta, prazo e ritmo próprio |
| `flow.rs` | Baixa a taxa ou pula quadros antes que se forme fila |
| `p2p.rs` | Link e conexão direta (QUIC, TLS 1.3), herdados do Prosa |
| `clip.rs` | Copiar e colar texto entre os dois; ignora o que gerenciadores de senha marcam como secreto |
| `bar.rs` | Controles por cima da tela remota |
| `input.rs` | Mouse e teclado pelo `SendInput` do Windows |
| `update.rs` | Baixa a versão nova do GitHub e confere o SHA-256 antes de instalar |
| `host.rs`, `viewer.rs`, `ui.rs` | Quem compartilha, quem assiste e a janela principal |

`montar.ps1` baixa o FFmpeg, compila e gera o instalador em `dist`. `AssistenciaRemota.exe medir` compara os codificadores deste PC (na versão de desenvolvimento). Testes: `cargo test`; os que mexem o mouse, `cargo test -- --include-ignored`.

`docs/` é a página do aplicativo. Para publicar uma versão, anexe **um só** instalador, com o nome `Instalar-AssistenciaRemota.exe`, a uma release `vX.Y.Z`: a página e a atualização do app usam esse nome.

## Limites

- A tela de bloqueio e o aviso de administrador do Windows não aparecem nem obedecem; a imagem volta em seguida.
- Janelas de administrador só obedecem se o app também estiver como administrador.
- Copiar e colar leva só texto, não arquivos nem imagens.
- Ctrl+Alt+Del não é enviado. Controle de videogame também não.
- Alguns jogos com anti-cheat recusam mouse e teclado vindos de programas.
- O link vale enquanto o compartilhamento estiver aberto. Quem o tem pode pedir para entrar, mas só entra se você aceitar.
- Se os roteadores impedirem a ligação direta, a conexão passa por um retransmissor público, mais lento. O conteúdo segue cifrado.

## Licença

O FFmpeg incluído é GPL. Se distribuir o programa, faça-o sob a GPL-3.0, com o código-fonte.
