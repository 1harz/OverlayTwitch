<p align="center">
  <img src="assets/icon.png" alt="HrzChat" width="84" />
</p>

<h1 align="center">HrzChat</h1>

<p align="center">
  Chat da Twitch e do TikTok transparente por cima do jogo, feito para quem joga em um monitor só.
</p>

---

## Como baixar

1. Clique aqui para abrir a página de download: **[Baixar HrzChat (Releases)](https://github.com/1harz/OverlayTwitch/releases/latest)**
2. Em **Assets**, clique em **`HrzChat.exe`** para baixar.
3. Abra o arquivo baixado com um duplo clique. Não precisa instalar nada.

---

## Se o Windows mostrar uma tela azul de aviso

Na primeira vez que você abrir o `HrzChat.exe`, o Windows pode mostrar o aviso **"O Windows protegeu o computador"**.

Isso é normal. Ele aparece porque o aplicativo é um projeto independente e não tem certificado pago da Microsoft. O programa é seguro e todo o código está aberto aqui nesta página.

Para abrir normalmente, faça os 2 passos abaixo (só precisa fazer isso uma vez):

1. Clique em **Mais informações**.
2. Clique em **Executar assim mesmo**.

![Como passar do aviso do Windows SmartScreen](assets/smartscreen-ajuda.png)

---

## Como usar

1. Digite o seu canal da Twitch, o seu usuário do TikTok ou os dois. Com os dois preenchidos, os chats aparecem juntos: **■** roxo marca as mensagens da Twitch e **♪** rosa as do TikTok.
2. Escolha o canto da tela e o tamanho da letra que preferir.
3. Clique em **Iniciar Overlay**.

O chat aparece transparente na tela e os cliques do mouse passam direto por ele, então não atrapalha durante o jogo.

No TikTok o chat só existe durante a live. Se você iniciar o overlay antes, ele fica aguardando e conecta sozinho, em até cerca de 30 segundos depois que a live começar.

**Importante:** deixe o jogo nas configurações de vídeo em **Tela Cheia em Janela** (também chamado de *Borderless* ou *Sem Bordas*) para o chat conseguir aparecer por cima.

---

<details>
<summary>Para desenvolvedores</summary>

Escrito em Rust usando as APIs nativas do Windows (Direct2D / DirectWrite / Win32).

```powershell
cargo run
cargo test
cargo build --release
```

</details>
