# HrzChat

Um overlay leve, invisível e "clicável através" (click-through) para ler o chat da sua live na Twitch mesmo quando você tem apenas um monitor. Perfeito para jogar sem perder a interação com seus viewers, sem precisar dar ALT+TAB toda hora!

---

## 📥 Para Usuários (Como Usar)

### Passo 1: Baixar o Aplicativo
1. Acesse a aba **[Releases](https://github.com/1harz/OverlayTwitch/releases/latest)** do repositório
2. Baixe o arquivo **`HrzChat.exe`**

### Passo 2: Executar o Aplicativo
✅ **Simples assim:** Dê um duplo clique no arquivo **`HrzChat.exe`**!

> **Nota:** Não é necessário instalar nada, compilar código ou usar o terminal. Apenas baixe e abra o `HrzChat.exe`!

### Passo 3: Configurar
1. Uma janela de **Controle** será aberta
2. Digite o nome do canal da Twitch que você quer monitorar (ex: seu próprio canal)
3. Ajuste as configurações de posição, tamanho e fonte conforme preferir
4. Clique em **Iniciar Overlay** e o chat aparecerá na sua tela

---

## ⚙️ Configurações do Overlay

- **Posição:** Defina onde o chat aparecerá na tela (um dos quatro cantos)
- **Largura e Altura:** Ajuste o tamanho do overlay
- **Tamanho da Fonte:** Aumente ou diminua o texto do chat para melhor leitura
- **Transparência:** O overlay é 100% transparente e click-through (os cliques passam através dele)

---

## 🎮 Como Usar Durante o Jogo

### Importante: Modo de Tela Cheia
Este overlay funciona "por cima" de outros aplicativos do Windows. Para funcionar enquanto você joga:

**Configure seus jogos no modo TELA CHEIA EM JANELA (Borderless / Windowed Full Screen)**

- A maioria dos jogos competitivos modernos possui essa opção nas configurações de vídeo
- Na Steam, você pode adicionar o parâmetro de launch: `-windowed -noborder`

### Funcionalidades Principais
- ✅ **100% Transparente:** O overlay fica invisível sobre o seu jogo
- ✅ **Click-through:** Os cliques do mouse "passam através" dele, então você nunca clicará no chat por engano
- ✅ **Sempre no topo:** O overlay permanece visível mesmo com outros programas abertos
- ✅ **Leve:** Um único `.exe` com menos de 1 MB, que usa cerca de 15 MB de memória

---

## 🛠️ Para Desenvolvedores

O aplicativo é escrito em [Rust](https://www.rust-lang.org/), direto sobre as APIs do Windows, sem navegador embutido.

### Instalação do Ambiente de Desenvolvimento

1. Instale o Rust por [rustup.rs](https://rustup.rs). No Windows ele também precisa do **Visual Studio Build Tools** com a carga de trabalho de C++ (o instalador do Rust orienta esse passo).

2. Clone o repositório:
```bash
git clone https://github.com/SeuUsuario/Overlay-Chat-Twitch.git
cd Overlay-Chat-Twitch
```

3. Execute o aplicativo em modo de desenvolvimento:
```bash
cargo run
```

Use `cargo test` para rodar os testes (`cargo test -- --ignored` roda os que precisam de internet, com a conexão real à Twitch).

### Como Compilar / Atualizar o `.exe`

Feche o HrzChat, se estiver aberto, e rode no PowerShell:
```powershell
cargo build --release
copy target\release\HrzChat.exe .
```

### Organização do Código

- **`src/panel.rs`**: janela de controle
- **`src/overlay.rs`**: janela transparente e desenho das mensagens (DirectWrite/Direct2D)
- **`src/chat.rs`**: conexão anônima com o chat da Twitch e reconexão automática
- **`src/config.rs`**: opções do painel, salvas em `%APPDATA%\HrzChat\config.ini`
- **`src/gdi.rs`**: utilitários de desenho

### Como Distribuir

Envie o arquivo `HrzChat.exe`. Ele funciona sozinho, sem instalar nada.

---

## 📝 Personalização

Sinta-se livre para customizar o overlay! As medidas, cores, contorno, sombra e animação do chat são constantes no início de `src/overlay.rs`. Depois de alterar, recompile o `.exe` como explicado acima.

---

## 📄 Licença

Este projeto é livre para uso e modificação. Sinta-se à vontade para adaptá-lo às suas necessidades!
