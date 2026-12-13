# Pits

[English](README.md) | 日本語

Pits は [Pinna](https://github.com/elsbrock/pinna) をもとに、ChatGPT Dots との音声通話を加えたフォークです。Echo Dot（第2世代）で起動ワードを話すかアクションボタンを押すと、自分の ChatGPT アカウントの Dot と音声で会話できます。通話は自宅のサーバーで動かす [dotdot](https://github.com/buddyh/dotdot) のブリッジを通ります。

Dots との通話のほかは Pinna と同じです。Home Assistant との連携、Standalone モード（自分で選んだ音声サービスと言語モデル、AI エージェント）、タイマーとアラーム、音楽の再生、ダッシュボードはそのまま使えます。

## 現在の状態

Pits は開発の初期段階です。自動テストとイメージのビルドは通っていますが、Echo Dot（第2世代）の実機で動かしたことはまだなく、本物の ChatGPT Dot と通話したこともありません。実機で確かめる項目は [docs/pits-device-test.md](docs/pits-device-test.md) にまとめてあります。

Pits は Pinna の公式リリースではなく、Pinna のプロジェクトとは関係のない個人のフォークです。Pinna への質問や不具合の報告に、Pits の動作を含めないでください。

## 仕組み

```
Echo Dot（第2世代）: Pits
  起動ワード、マイク、エコーキャンセル、スピーカー、リング、ボタン
        │  WebSocket（dotdot のプロトコル）、16 kHz モノラルの音声
        ▼
自宅のサーバー: dotdot のブリッジ
  ChatGPT にログインしたブラウザ
        │
        ▼
ChatGPT Dots
```

- Echo Dot はブリッジと音声を直接やり取りします。途中で文字起こしや音声合成は行いません。
- ブラウザはサーバーで動かし、Echo Dot では動かしません。
- ChatGPT へのログインは、利用者本人がサーバーで `dotdot login` を実行して行います。
- ブリッジへの接続にはトークンが必要です。暗号化しない `ws://` で接続できるのは、LAN や Tailscale のようなプライベートなアドレスだけです。それ以外のアドレスには証明書を検証する `wss://` で接続します。

## 音声を送る条件

マイクの音声がブリッジに送られるのは、次の3つがそろったときだけです。

- Echo Dot で通話を始めた（起動ワード、アクションボタン、ダッシュボードのいずれか）。
- ブリッジが通話中になった。
- マイクがオンになっている。

起動ワードを検知する前の音声は送りません。ミュート、通話の終了、接続の切断では、送信をすぐに止めます。Echo Dot もブリッジも音声を録音しません。

起動ワードを話せば、Echo Dot の近くにいる人は誰でも、あなたの ChatGPT アカウント（メモリや過去の会話を含む）と話せます。Pinna の話者識別はこれを防ぎません。起動ワードとアクションボタンの設定は、このことを踏まえて決めてください。

## 導入手順

導入は次の順に進めます。各手順のコマンドをどのコンピューターで実行するかを見出しの下に書いています。

1. サーバーにブリッジを用意する
2. Echo Dot に書き込むイメージを用意する
3. Echo Dot のバックアップを取る
4. Echo Dot に書き込む
5. Echo Dot を Wi-Fi につなぐ
6. Echo Dot をブリッジにつなぐ
7. 起動ワードとアクションボタンを設定する
8. 通話を試す

初めて導入するときは、[実機検証のチェックリスト](docs/pits-device-test.md) も手元に置き、結果を書き込みながら進めてください。

### 必要なもの

- Echo Dot（第2世代）。ブートローダーが amonet でアンロックされ、Kaeru が入っている必要があります。Kaeru はシステムの求めに応じて fastboot を開く、ブートローダーへの小さな追加です。アンロックの方法は [Pinna の What you need](website/src/content/docs/requirements.md) にあります。
- 常時起動している Linux のサーバー。手順は Ubuntu の例です。ChatGPT への最初のログインでブラウザの画面を開くため、デスクトップの画面を使えるようにしておきます。ログインのあとは画面がなくても動きます。
- Dots を使える ChatGPT のアカウント。
- 書き込みに使うコンピューター。`fastboot`、`adb`、`sha256sum` を使える必要があります。
- Echo Dot とコンピューターをつなぐ micro-USB ケーブル。Echo Dot（第2世代）はこのケーブルで給電とコンピューターとの接続を両方行います。

### 1. サーバーにブリッジを用意する

ここのコマンドはすべてサーバーで、ブリッジを動かすユーザーとして実行します。手順は dotdot の README に沿っています。dotdot の README が変わっていないかも確かめてください。

1. PipeWire の道具を入れます。Google Chrome か Chromium も必要なので、入っていなければ入れます。

   ```sh
   sudo apt install pipewire pipewire-pulse pulseaudio-utils
   ```

2. dotdot を入れます。ビルド済みのものを使う場合は次のとおりです。

   ```sh
   curl -fsSL https://github.com/buddyh/dotdot/releases/latest/download/install.sh | sh
   ```

   Rust の Cargo で入れる場合は次のとおりです。

   ```sh
   cargo install dotdot-bridge
   ```

3. 設定用のフォルダを作り、設定ファイルを作って、ほかのユーザーが読めないようにします。

   ```sh
   mkdir -p ~/.config/dotdot && cd ~/.config/dotdot
   dotdot init
   chmod 600 .env config.local.toml
   ```

   `dotdot init` は `config.local.toml` と `.env` を作ります。`.env` の `DOTDOT_TOKEN` は、Echo Dot がブリッジに接続するためのトークンです。あとで使うので控えておき、ほかの人には見せないでください。

4. 同じフォルダで、デスクトップの画面から ChatGPT にログインします。

   ```sh
   dotdot login
   ```

   ブラウザの画面が開きます。ChatGPT にログインして Dot を開き、画面を閉じます。ログインの情報（Cookie）は `.chromium-profile/` に保存されるので、ほかのユーザーが読めないようにします。

   ```sh
   chmod 700 .chromium-profile
   ```

5. 設定を確かめます。

   ```sh
   dotdot doctor --check-selectors
   ```

   画面を出さずにブラウザを起動し、ログインが有効か、通話のボタンを見つけられるかを確かめます。

6. ブリッジをサービスとして登録し、サーバーの起動時に自動で始まるようにします。

   ```sh
   dotdot install-service
   sudo loginctl enable-linger "$USER"
   ```

   `dotdot install-service` は、systemd のユーザーサービス `dotdot-bridge` を登録して起動します。`enable-linger` を設定すると、ログアウトしてもサービスが動き続け、サーバーの再起動後にも自動で始まります。

7. ブリッジが動いていることを確かめます。

   ```sh
   systemctl --user status dotdot-bridge
   ```

   ログは次のコマンドで見られます。

   ```sh
   journalctl --user -u dotdot-bridge -f
   ```

ブリッジはサーバーのすべてのアドレスのポート 8765 で接続を待ちます（`config.local.toml` の `host = "0.0.0.0"`）。来客も使うネットワークでは、`host` を Echo Dot から届くアドレスに変え、ファイアウォールで Echo Dot だけを通します。次の例の `192.168.1.42` は Echo Dot のアドレスに置き換えてください。

```sh
sudo ufw allow from 192.168.1.42 to any port 8765 proto tcp
```

ポート 8765 をインターネットに公開しないでください。ブリッジは暗号化しない `ws://` で通信します。

#### Echo Dot とサーバーが別のネットワークにある場合

Echo Dot では Tailscale は動きません。次のどれかの方法でブリッジに届くようにします。

- 同じネットワークにある場合は、サーバーの LAN のアドレスを使います（例: `ws://192.168.1.20:8765/ws`）。
- Echo Dot のネットワークにあるコンピューターを Tailscale のサブネットルーターにし、ルーターが Tailscale のアドレス範囲あての通信をそのコンピューターに送る場合は、サーバーの Tailscale のアドレスを使います（例: `ws://100.64.0.5:8765/ws`）。
- 有効な証明書を持つリバースプロキシをブリッジの前に置く場合は、その `wss://` のアドレスを使います。Echo Dot は証明書を検証し、有効でない証明書は受け付けません。

### 2. Echo Dot に書き込むイメージを用意する

Pits のイメージは公開していません。このリポジトリに push できる人だけが、下書きのリリースからダウンロードできます。

ブラウザで GitHub にログインし、このリポジトリの **Releases** から `pits-v0.1.0` のような下書きを開いて、すべてのファイルを1つのフォルダにダウンロードします。GitHub CLI を使う場合は、書き込みに使うコンピューターで次を実行します。

```sh
gh release download pits-v0.1.0 --repo KusyFN/Pits --dir pits-v0.1.0
```

ダウンロードしたフォルダで、ファイルが壊れていないかを確かめます。すべての行に `OK` と出れば問題ありません。

```sh
cd pits-v0.1.0
sha256sum -c SHA256SUMS
```

イメージを自分でビルドすることもできます。その方法は「[ビルド](#ビルド)」にあります。

### 3. Echo Dot のバックアップを取る

書き込みのあとで元のファームウェアに戻したい場合は、先にバックアップを取ります。Pits を書き込むと、Echo Dot のファームウェアは置き換わり、データの領域（`userdata`）は消えます。

- Amazon のファームウェアのまま使っている場合は、Pinna のリポジトリにあるスクリプトでバックアップを取ります。Amazon のファームウェアに戻せるのは、このバックアップだけです。Echo Dot で Amazon のファームウェアが動いていて、`adb` から接続できる状態で、書き込みに使うコンピューターで次を実行します。空き容量が約 8 GB 必要です。

  ```sh
  git clone https://github.com/elsbrock/pinna.git
  cd pinna
  scripts/backup-gen2.sh ~/echo-backups/echodot2-$(date +%F)
  ```

  バックアップのフォルダは別のディスクにも写しておいてください。
- Pinna が入っている場合は、Pinna のリリースを同じ手順で書き込めば Pinna に戻せます。Pits から Pinna に戻すときも、ルートファイルシステムとブートイメージを両方書き込み、`userdata` は消えます。

### 4. Echo Dot に書き込む

ここのコマンドは書き込みに使うコンピューターで、手順 2 のイメージのフォルダで実行します。

1. Echo Dot の電源ケーブルを抜きます。
2. 音量ダウンのボタンを押したまま、micro-USB ケーブルで Echo Dot をコンピューターにつなぎます。
3. リングの表示が変わったら、ボタンを放します。これで Echo Dot が fastboot の状態になります。
4. コンピューターが Echo Dot を認識しているかを確かめます。

   ```sh
   fastboot devices
   ```

5. Echo Dot とイメージを確かめます。このコマンドは何も書き込みません。

   ```sh
   ./flash-gen2.sh check
   ```

   製品名に `BISCUIT`（Echo Dot（第2世代））と表示され、パーティションの大きさと2つのイメージのチェックサムが出ることを確かめます。

6. ルートファイルシステムを書き込みます。スクリプトは `SHA256SUMS` でファイルを確かめ、確認を求めてから `system_a` に書き込みます。このとき `userdata` は消えます。

   ```sh
   ./flash-gen2.sh root
   ```

7. 続けてブートイメージを書き込みます。スクリプトは確認を求めてから `boot_a` と `boot_b` に書き込み、Echo Dot を再起動します。

   ```sh
   ./flash-gen2.sh boot
   ```

8. 約 20 秒待ちます。コンピューターに **Pinna (Echo Dot 2nd gen)** という USB 機器が現れれば、Pits が起動しています。**Pinna rescue** と表示された場合は、起動できるものが見つかっていません。ブラウザで `http://10.42.0.1` を開くと理由が表示されます。「[元に戻す](#元に戻す)」も見てください。

### 5. Echo Dot を Wi-Fi につなぐ

Wi-Fi の設定は Echo Dot のダッシュボードで行います。USB ケーブルでつないだままなら、コンピューターのブラウザで `http://10.42.0.1/` を開きます。

1. **Network** を開き、**Join a network** の **Scan** を選びます。
2. 自宅のネットワークを選び、パスワードを入力して **Join** を選びます。名前を表示しないネットワークは、**Join a hidden network** を選んで名前を入力します。
3. つながると、**Keep** とネットワークの名前、Echo Dot の新しいアドレスが表示されます。**Keep it** を選びます。選ばないと、5 分後か再起動したときに元の設定に戻ります。

ケーブルを使わない場合は、Echo Dot が出す **Pinna setup** で始まる名前の Wi-Fi（パスワードは `pinnasetup`）に、スマートフォンからつないで設定することもできます。この方法はまだ実機で確かめられていません。手順は [Pinna の Connect to Wi-Fi](website/src/content/docs/flash.md#connect-to-wi-fi) にあります。

Echo Dot（第2世代）は WPA3 だけを許可するネットワーク、エンタープライズ（802.1X）のネットワーク、WEP のネットワークにはつながりません。

### 6. Echo Dot をブリッジにつなぐ

ここからは、Echo Dot の新しいアドレス（例: `http://pinna-2a914e.local/`）をブラウザで開いて操作します。

1. **Assistant > ChatGPT Dots** を開きます。
2. **Bridge** の **Bridge address** に、ブリッジのアドレスを入力します（例: `ws://192.168.1.20:8765/ws`）。
3. **Token** に、サーバーの `~/.config/dotdot/.env` にある `DOTDOT_TOKEN` の値を入力し、**Save** を選びます。
4. **Assistant** の **ChatGPT Dots** をオンにします。接続すると **Connected to chatgpt-dot-call** と表示されます。
5. **Call** の **Check** を選びます。「The bridge answered in … ms」と表示されれば、ブリッジまでの往復ができています。

保存したトークンは末尾の4文字しか表示されません。アドレスを変えると、保存していたトークンは消えます。新しいアドレスで使うトークンを、もう一度入力してください。

### 7. 起動ワードとアクションボタンを設定する

「Hey Dot」の起動ワードモデルは、Pinna にも公開されているモデル集にもありません。NVIDIA の GPU があるパソコンで、[「Hey Dot」の起動ワードを学習する](docs/pits-hey-dot.md)（英語）の手順に従って自分で作ります。openWakeWord の学習をコンテナの中で実行するため、何時間もかかります。GPU での所要時間はまだ測っていません。できたら次のように設定します。

1. Echo Dot のダッシュボードの **Voice & sound > Wake words** で、フレーズを `Hey Dot` として `hey_dot.onnx` を追加します。
2. **Voice & sound** の **Wake word** で **Hey Dot** を選び、Echo Dot がこの起動ワードを聞き取るようにします。Home Assistant モードで Home Assistant に接続しているときは、代わりに Home Assistant のデバイスのページで選びます。
3. **Assistant > ChatGPT Dots** の **Wake word** で **Hey Dot** を選びます。この一覧には、Echo Dot が聞き取る起動ワードだけが出ます。

GPU がない場合は、Home Assistant の文書の [Create your own wake word](https://www.home-assistant.io/voice_control/create_wake_word/) に従い、ブラウザの Google Colab で学習することもできます。起動ワードには `hey dot` と入力します。

どちらの学習も英語の合成音声で行うため、日本語を話す人の「Hey Dot」をどこまで聞き取れるかは確かめていません。ふだん話す場所から試し、ダッシュボードの **Recent wakes** で検知の様子を見てください。

アクションボタンで通話を始めたい場合は、**Assistant > ChatGPT Dots** の **Action button** をオンにします。

### 8. 通話を試す

「Hey Dot」と話すか、アクションボタンを押します。ダッシュボードの **Start call** でも始められます。

| 見えるもの、聞こえるもの | 意味 |
| --- | --- |
| リングが Thinking になる | ブリッジが通話を開いています |
| 接続音のあと、リングが Listening になる | 通話がつながりました。話してください |
| リングが Speaking になる | ChatGPT が話しています。途中で話しかけて割り込めます |
| 終了音のあと、待機中のリングに戻る | 通話が終わりました |
| エラーのリングとエラー音 | 通話に失敗しました。理由はダッシュボードに表示されます |
| 赤いリング | マイクがオフです。音声は送られません |

通話は、アクションボタンを押したとき、ダッシュボードで **End call** を選んだとき、**Idle time** のあいだ誰も話さなかったとき、**Longest call** に達したとき、接続が切れたときに終わります。通話中に起動ワードを話しても何も起きません。

## 使い方

| 操作 | 動作 |
| --- | --- |
| 起動ワード（例: 「Hey Dot」） | 通話を始めます |
| アクションボタン | 待機中なら通話を始め、通話中なら終えます |
| マイクオフボタン | マイクを切ります。通話中は音声の送信が止まります |
| 音量ボタン | 音量を変えます |
| ダッシュボードの **Assistant > ChatGPT Dots** | 有効化、ブリッジの接続先とトークン、接続の確認、通話の開始と終了、起動ワード、無操作で終わるまでの時間、最長の通話時間、再接続の設定 |

Dots に振り分けていない起動ワードは、これまでどおり Home Assistant か Standalone モードに届きます。

## うまくいかないとき

**Assistant > ChatGPT Dots** の **Call** に、最後のエラーと対処が表示されます。

| エラー | 対処 |
| --- | --- |
| ChatGPT needs a sign-in | ChatGPT からログアウトされています。サーバーの `~/.config/dotdot` で `dotdot login` を実行します。ブラウザのプロファイルが使用中と出たら、先に `systemctl --user stop dotdot-bridge` でブリッジを止め、ログインのあとで `systemctl --user start dotdot-bridge` で起動します |
| The token is refused | サーバーの `.env` の `DOTDOT_TOKEN` を、**Token** にもう一度入力します |
| The bridge can't be reached | ブリッジのサービスが動いているか、アドレスとポート、ファイアウォールを確かめます |
| The bridge reports an error | ブリッジのログを見ます。ChatGPT のウェブアプリが変わった場合は、dotdot を更新して `dotdot doctor --check-selectors` を実行します |
| The bridge isn't compatible | ブリッジのプロトコルのバージョンが 1 でないか、音声の形式が 16 kHz、モノラル、16 ビット、20 ms のフレームではありません。dotdot を更新するか、`config.local.toml` の `[pipewire]` を 16000 Hz、1 チャンネル、20 ms のフレームに戻します |

ブリッジがつなぐ Echo Dot は1台だけです。2台目が接続すると、1台目の接続が切れます。

## 元に戻す

- Pits の動作がおかしいときは、ダッシュボードで **ChatGPT Dots** をオフにします。Echo Dot は Pinna と同じように動きます。
- 新しいイメージが起動しないときは、Echo Dot が前に起動できた側の領域に戻ります。詳しくは [Pinna の Recover a device](website/src/content/docs/recovery.md) にあります。
- Pinna に戻すときは、Pinna のリリースを「[4. Echo Dot に書き込む](#4-echo-dot-に書き込む)」と同じ手順で書き込みます。`root` と `boot` を両方書き込み、`userdata` は消えます。
- Amazon のファームウェアに戻すときは、Echo Dot を fastboot の状態にし、手順 3 のバックアップの中の `partitions` フォルダを指定して実行します。

  ```sh
  ./flash-gen2.sh restore ~/echo-backups/echodot2-2026-12-12/partitions
  ```

  フォルダ名の日付はバックアップを取った日に置き換えてください。

## イメージと署名

- ソースコードは公開していますが、Echo Dot に書き込むイメージは公開していません。イメージには、ライセンスの表記がない Amazon の Wi-Fi と Bluetooth のファームウェアと、マイクの FPGA ビットストリームが入っているためです。
- `pits-v*` のタグを push すると、GitHub Actions がイメージをビルドして Pits の署名鍵で署名し、下書きのリリースに置きます。下書きのリリースはこのリポジトリに push できる人にしか見えません。リリースを公開しないでください。
- Pits のイメージは Pinna の署名鍵（`keys/release.pub`）で署名されたリリースを受け付けません。そのため、Pinna の更新が Pits を上書きすることはありません。ダッシュボードの **System > Updates** は、初めは **Off** になっています。
- Pits を新しいバージョンにするときも、最初と同じ手順で書き込みます。

## ビルド

イメージは x86_64 の Linux（ブリッジを動かす Ubuntu サーバーなど）でビルドします。Nix を推奨しますが、必須ではありません。リポジトリのフォルダで次を実行します。

```sh
just keygen      # 自分の署名鍵を作る（secrets/release.key と secrets/release.pub）
just all         # カーネル、起動ワードのモデル、ルートファイルシステム、ブートイメージ
just check       # Rust の書式、Clippy、テスト
just web-check   # ダッシュボードとサイトの検査
```

自分の鍵でビルドしたイメージは、その鍵で署名したイメージしか受け付けません。Pits の署名鍵で署名したイメージとは、互いに更新できません。`secrets/` の中身はコミットしないでください。詳しくは [docs/pits.md の "Build"](docs/pits.md#build) にあります。

GitHub Actions の `pits-ci` は push のたびに Rust の書式、Clippy、テストと、ダッシュボードの検査とビルドを実行します。

## 文書

| 文書 | 内容 |
| --- | --- |
| [docs/pits.md](docs/pits.md) | Pits が加えたもの、ビルド、イメージと署名、本家への追従、テスト結果、既知の問題 |
| [docs/pits-device-test.md](docs/pits-device-test.md) | 実機で確かめる項目のチェックリスト |
| [docs/adr/0050-chatgpt-dots.md](docs/adr/0050-chatgpt-dots.md) | 設計の判断とその理由 |
| [website/src/content/docs/chatgpt-dots.md](website/src/content/docs/chatgpt-dots.md) | ブリッジの導入とダッシュボードの操作（英語） |

docs/ と website/ の文書は英語です。Pinna 本体の使い方は [Pinna の公式サイト](https://getpinna.dev/) を見てください。

## 本家 Pinna への追従

`upstream` が本家（elsbrock/pinna）、`origin` がこのフォークです。本家の更新は `git rebase upstream/main` で取り込みます。Pits の変更はなるべく新しいファイルに置き、本家のファイルへの変更は数行のフックにとどめています。本家のワークフロー（`ci.yml`、`release.yml`、`deploy-site.yml`）は、ファイルを書き換えずに、このフォークの GitHub の設定で無効にしています。手順は [docs/pits.md の "Follow upstream"](docs/pits.md#follow-upstream) にあります。

本家への変更の提案やプルリクエストは送っていません。

## ライセンス

MIT ライセンスです（`LICENSE`）。Pinna の著作権表示はそのまま残しています。例外として、`kernel/patches/` と `tools/wmt/` は、もとのコードと同じ GPL-2.0 です。Amazon のファームウェアとマイクの FPGA ビットストリームはリポジトリに含まず、`just firmware` が変更せずに取得します。これらには MIT ライセンスは適用されません。

Pinna の一部は [LibreEcho](https://github.com/aslater3/LibreEcho) から移植されています。ChatGPT Dots のクライアントは、[dotdot](https://github.com/buddyh/dotdot)（MIT）の一部を移植しています。dotdot のブリッジ本体は含みません。移植したコードの表記は `THIRD-PARTY-NOTICES.md` にあります。

Pits と Pinna と dotdot は、OpenAI とも Amazon とも関係のない独立したプロジェクトです。Echo と Echo Dot は Amazon の商標です。ChatGPT の利用規約を守るのは利用者の責任です。ChatGPT がウェブアプリを変えると、dotdot が更新されるまで通話できなくなることがあります。
