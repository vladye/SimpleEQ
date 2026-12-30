<p align="center">
  <img src="docs/images/logo.png" width="84" alt="">
</p>

<h1 align="center">SimpleEQ</h1>

<p align="center">
  Простий еквалайзер для всього, що ти чуєш і кажеш у Windows 11.<br>
  Навушники, мікрофон і твої плагіни VST. Безкоштовно, з відкритим кодом, один файл.
</p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/vladye/SimpleEQ?label=version&color=555" alt="Версія"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-555" alt="Ліцензія MIT"></a>
  <img src="https://img.shields.io/badge/Windows-11-555" alt="Windows 11">
</p>

<p align="center">
  <a href="../../releases/latest/download/SimpleEQ.exe"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/download-dark.uk.svg"><img src="docs/images/download-light.uk.svg" alt="Завантажити для Windows" height="52"></picture></a><br>
  <sub>Один файл, без встановлення й реєстрації</sub>
</p>

<p align="center"><sub><a href="README.md">English</a> &nbsp;·&nbsp; <b>Українська</b> &nbsp;·&nbsp; <a href="README.ru.md">Русский</a></sub></p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/window-dark.uk.png">
    <img src="docs/images/window-light.uk.png" width="100%" alt="Вікно SimpleEQ: графік еквалайзера з живим спектром, Gain і три плагіни праворуч">
  </picture>
</p>

## Що всередині

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/tile-eq.uk.png" width="100%" alt="Графік еквалайзера з точками"><br>
      <b>Еквалайзер на графіку</b><br>
      До 64 точок. Тягни їх або вписуй точні числа.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/tile-plugins.uk.png" width="100%" alt="Три плагіни ланцюжком"><br>
      <b>Твої плагіни</b><br>
      VST2 і VST3 ланцюжком. Їх чують усі програми.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/tile-headphones.uk.png" width="100%" alt="Пошук моделі навушників"><br>
      <b>Корекція навушників</b><br>
      Впиши модель і вибери її. Є приблизно 6000, з AutoEq.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/tile-looks.uk.png" width="100%" alt="Програма, наполовину чорна, наполовину біла"><br>
      <b>Чорна або біла</b><br>
      І українською, англійською чи російською.
    </td>
  </tr>
</table>

Мікрофон і навушники налаштовуються окремо. У кожного свої профілі, і SimpleEQ пам'ятає їх для кожного пристрою. На графіку видно звук до і після, будь-яку зміну можна скасувати, а ще можна послухати себе.

## Почати

1. **[Завантаж](../../releases/latest/download/SimpleEQ.exe)** `SimpleEQ.exe` і поклади туди, де він і лишиться.
2. **Запусти.** Якщо Windows напише, що «захистила ваш комп'ютер», натисни **«Докладніше»**, потім **«Усе одно запустити»**. SimpleEQ без підпису, бо сертифікат коштує грошей.
3. **Натисни «Підключити»**, увімкни свій мікрофон і натисни **«Застосувати»**. Для навушників зроби те саме на вкладці **«Вихід»**. Windows попросить дозвіл, а звук зникне на кілька секунд.

Щоб SimpleEQ працював після кожного перезавантаження, увімкни в **«Налаштуваннях»** **«Запускати разом з Windows»**: поки програма закрита, звук іде без змін.

> [!NOTE]
> Це перша версія, поки що перевірена на одному комп'ютері з Windows 11. Якщо щось не працює, [напиши про це](../../issues).

## Питання

<details>
<summary><b>Я не розбираюсь у звуці. З чого почати?</b></summary>
<br>

**Навушники:** на вкладці **«Вихід»** натисни **«Корекція навушників»** і впиши свою модель. Це все.

**Мікрофон:** на вкладці **«Вхід»** натисни **«Одна точка»** і вибери для неї **«Зріз низу»** приблизно на 80 Гц: гул і стук по столу стануть тихішими. Якщо голос затихий, трохи додай **Gain**. **«До / після»** покаже, що змінилося, а кнопка з навушниками дасть це почути.

</details>

<details>
<summary><b>Як прибрати шум із мікрофона?</b></summary>
<br>

Свого шумодава в SimpleEQ немає. Додай для цього безкоштовний плагін, наприклад [RNNoise](https://github.com/werman/noise-suppression-for-voice): натисни **«Додати плагін»**, один раз вибери його папку, а потім сам плагін. Компресор чи гейт є в безкоштовних [ReaPlugs](https://www.reaper.fm/reaplugs/).

</details>

<details>
<summary><b>Це безпечно?</b></summary>
<br>

Код відкритий. SimpleEQ не записує твій звук і нікуди його не надсилає. В інтернет ходить лише раз на день, спитати GitHub про нову версію, і це можна вимкнути.

Дві речі варто знати наперед. Щоб підключитися до пристрою, йому потрібен дозвіл адміністратора. І він змінює налаштування Windows (`DisableProtectedAudioDG`), щоб вона завантажувала звукові ефекти без підпису Microsoft. Поки воно ввімкнене, деякі захищені від копіювання фільми чи музика можуть не відтворюватися.

</details>

<details>
<summary><b>Чи буде затримка, чи гальмуватиме комп'ютер?</b></summary>
<br>

Еквалайзер затримки не додає. У плагіна може бути своя, а «Запас для важких плагінів» додає ще 10 мс. На швидкому комп'ютері обробка звуку забирала приблизно 1% одного ядра. Відкрите вікно бере більше, бо графік рухається, тож на час гри закрий його: SimpleEQ далі працює в треї. Затримку й навантаження на твоєму комп'ютері видно внизу праворуч.

</details>

<details>
<summary><b>У Discord не чують різниці</b></summary>
<br>

Вибери в Discord той самий мікрофон, який увімкнено в SimpleEQ. Якщо голос звучить дивно, вимкни шумодав самого Discord, щоб два не працювали одночасно. Програми, які обходять ефекти Windows, наприклад музичні з ASIO чи програвачі в монопольному режимі, через SimpleEQ не йдуть.

</details>

<details>
<summary><b>У якому порядку все працює?</b></summary>
<br>

Еквалайзер і **Gain**, а потім твої плагіни згори вниз. Наприкінці стоїть захист, який не дає звуку хрипіти від гучності.

</details>

<details>
<summary><b>Як оновити?</b></summary>
<br>

Коли біля **«Налаштувань»** з'явиться маленька крапка, відкрий їх і натисни **«Оновити»**. SimpleEQ завантажить нову версію, замінить себе й запуститься знову. Нового файлу не буде: оновлюється той самий `SimpleEQ.exe` на своєму місці, а профілі лишаються. Версію написано в **«Налаштуваннях»**.

</details>

<details>
<summary><b>Як вимкнути або прибрати?</b></summary>
<br>

**«Вийти»** в **«Налаштуваннях»** зупиняє його, і за дві секунди звук такий, як був. Щоб прибрати все, натисни **«Прибрати…»** біля напису «Прибрати SimpleEQ з Windows», потім **«Вийти»** і видали файл. Твої профілі лишаться в `C:\ProgramData\SimpleEQ`.

</details>

<details>
<summary><b>Які плагіни підходять?</b></summary>
<br>

64-бітні ефекти VST2 і VST3, наприклад безкоштовні [ReaPlugs](https://www.reaper.fm/reaplugs/). Інструменти, MIDI та оболонки VST2 на кшталт Waves не працюють.

</details>

<details>
<summary><b>Для розробників</b></summary>
<br>

Потрібні [Rust](https://rustup.rs) і Visual Studio Build Tools з Windows SDK.

```powershell
cargo test --workspace
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

Щоб роздивитися все й не чіпати свій звук, запусти з `--demo`: програма беззвучно проганяє вигаданий звук через справжню обробку. Картинки на цій сторінці зроблено саме так.

| Папка | Що в ній |
| --- | --- |
| `crates/simpleeq-core` | Фільтри, лімітер, налаштування і спільна пам'ять між Windows та програмою |
| `crates/simpleeq-apo` | Модуль, який працює всередині служби звуку Windows |
| `crates/simpleeq-host` | Запуск плагінів VST2 і VST3 |
| `crates/simpleeq-setup` | Підключення до пристроїв і повернення всього назад |
| `crates/simpleeq-app` | Вікно і все, що за ним |

[Як це влаштовано](docs/architecture.md) · [Що змінилося](CHANGELOG.md), обидві сторінки англійською

</details>

---

<sub>Ідея, рішення й тестування: <a href="https://github.com/vladye">vladye</a>. Код: <a href="https://claude.com/claude-code">Claude</a>, штучний інтелект від Anthropic. Корекції для навушників узято з <a href="https://github.com/jaakkopasanen/AutoEq">AutoEq</a>, автор Jaakko Pasanen. Усе інше записано в <a href="THIRD-PARTY-LICENSES.txt">THIRD-PARTY-LICENSES.txt</a>. <a href="LICENSE">Ліцензія MIT</a>. VST є торговою маркою Steinberg Media Technologies GmbH. SimpleEQ не пов'язаний зі Steinberg чи з іншими проєктами з такою самою назвою.</sub>
