<p align="center">
  <img src="docs/images/logo.png" width="84" alt="">
</p>

<h1 align="center">SimpleEQ</h1>

<p align="center">
  Простой эквалайзер для всего, что ты слышишь и говоришь в Windows 11.<br>
  Наушники, микрофон и твои плагины VST. Бесплатно, с открытым кодом, один файл.
</p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/vladye/SimpleEQ?label=version&color=555" alt="Версия"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-555" alt="Лицензия MIT"></a>
  <img src="https://img.shields.io/badge/Windows-11-555" alt="Windows 11">
</p>

<p align="center">
  <a href="../../releases/latest/download/SimpleEQ.exe"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/download-dark.ru.svg"><img src="docs/images/download-light.ru.svg" alt="Скачать для Windows" height="52"></picture></a><br>
  <sub>Один файл, без установки и регистрации</sub>
</p>

<p align="center"><sub><a href="README.md">English</a> &nbsp;·&nbsp; <a href="README.uk.md">Українська</a> &nbsp;·&nbsp; <b>Русский</b></sub></p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/window-dark.ru.png">
    <img src="docs/images/window-light.ru.png" width="100%" alt="Окно SimpleEQ: график эквалайзера с живым спектром, Gain и три плагина справа">
  </picture>
</p>

## Что внутри

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/tile-eq.ru.png" width="100%" alt="График эквалайзера с точками"><br>
      <b>Эквалайзер на графике</b><br>
      До 64 точек. Тяни их или вписывай точные числа.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/tile-plugins.ru.png" width="100%" alt="Три плагина цепочкой"><br>
      <b>Твои плагины</b><br>
      VST2 и VST3 цепочкой. Их слышат все программы.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/tile-headphones.ru.png" width="100%" alt="Поиск модели наушников"><br>
      <b>Коррекция наушников</b><br>
      Впиши модель и выбери её. Их примерно 6000, из AutoEq.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/tile-looks.ru.png" width="100%" alt="Программа, наполовину чёрная, наполовину белая"><br>
      <b>Чёрная или белая</b><br>
      И на украинском, английском или русском.
    </td>
  </tr>
</table>

Микрофон и наушники настраиваются отдельно. У каждого свои профили, и SimpleEQ помнит их для каждого устройства. На графике виден звук до и после, любое изменение можно отменить, а ещё можно послушать себя.

## Начать

1. **[Скачай](../../releases/latest/download/SimpleEQ.exe)** `SimpleEQ.exe` и положи туда, где он и останется.
2. **Запусти.** Если Windows напишет, что «защитила ваш компьютер», нажми **«Подробнее»**, потом **«Выполнить в любом случае»**. SimpleEQ без подписи, потому что сертификат стоит денег.
3. **Нажми «Подключить»**, включи свой микрофон и нажми **«Применить»**. Для наушников сделай то же на вкладке **«Выход»**. Windows попросит разрешение, а звук пропадёт на несколько секунд.

Чтобы SimpleEQ работал после каждой перезагрузки, включи в **«Настройках»** **«Запускать вместе с Windows»**: пока программа закрыта, звук идёт без изменений.

> [!NOTE]
> Это первая версия, пока проверенная на одном компьютере с Windows 11. Если что-то не работает, [напиши об этом](../../issues).

## Вопросы

<details>
<summary><b>Я не разбираюсь в звуке. С чего начать?</b></summary>
<br>

**Наушники:** на вкладке **«Выход»** нажми **«Коррекция наушников»** и впиши свою модель. Это всё.

**Микрофон:** на вкладке **«Вход»** нажми **«Одна точка»** и выбери для неё **«Срез низа»** примерно на 80 Гц: гул и стук по столу станут тише. Если голос слишком тихий, немного прибавь **Gain**. **«До / после»** покажет, что изменилось, а кнопка с наушниками даст это услышать.

</details>

<details>
<summary><b>Как убрать шум из микрофона?</b></summary>
<br>

Своего шумодава в SimpleEQ нет. Добавь для этого бесплатный плагин, например [RNNoise](https://github.com/werman/noise-suppression-for-voice): нажми **«Добавить плагин»**, один раз выбери его папку, а потом сам плагин. Компрессор или гейт есть в бесплатных [ReaPlugs](https://www.reaper.fm/reaplugs/).

</details>

<details>
<summary><b>Это безопасно?</b></summary>
<br>

Код открыт. SimpleEQ не записывает твой звук и никуда его не отправляет. В интернет ходит только раз в день, спросить GitHub о новой версии, и это можно выключить.

Две вещи стоит знать заранее. Чтобы подключиться к устройству, ему нужно разрешение администратора. И он меняет настройку Windows (`DisableProtectedAudioDG`), чтобы она загружала звуковые эффекты без подписи Microsoft. Пока она включена, некоторые защищённые от копирования фильмы или музыка могут не воспроизводиться.

</details>

<details>
<summary><b>Будет ли задержка, будет ли тормозить компьютер?</b></summary>
<br>

Эквалайзер задержки не добавляет. У плагина может быть своя, а «Запас для тяжёлых плагинов» добавляет ещё 10 мс. На быстром компьютере обработка звука занимала примерно 1% одного ядра. Открытое окно берёт больше, потому что график движется, так что на время игры закрой его: SimpleEQ продолжит работать в трее. Задержку и нагрузку на твоём компьютере видно внизу справа.

</details>

<details>
<summary><b>В Discord не слышат разницы</b></summary>
<br>

Выбери в Discord тот же микрофон, который включён в SimpleEQ. Если голос звучит странно, выключи шумоподавление самого Discord, чтобы два не работали одновременно. Программы, которые обходят эффекты Windows, например музыкальные с ASIO или плееры в монопольном режиме, через SimpleEQ не идут.

</details>

<details>
<summary><b>В каком порядке всё работает?</b></summary>
<br>

Эквалайзер и **Gain**, а потом твои плагины сверху вниз. В конце стоит защита, которая не даёт звуку хрипеть от громкости.

</details>

<details>
<summary><b>Как обновить?</b></summary>
<br>

Когда возле **«Настроек»** появится маленькая точка, открой их и нажми **«Обновить»**. SimpleEQ скачает новую версию, заменит себя и запустится снова. Нового файла не будет: обновляется тот же `SimpleEQ.exe` на своём месте, а профили остаются. Версия написана в **«Настройках»**.

</details>

<details>
<summary><b>Как выключить или убрать?</b></summary>
<br>

**«Выйти»** в **«Настройках»** останавливает его, и через две секунды звук такой, как был. Чтобы убрать всё, нажми **«Убрать…»** рядом с надписью «Убрать SimpleEQ из Windows», потом **«Выйти»** и удали файл. Твои профили останутся в `C:\ProgramData\SimpleEQ`.

</details>

<details>
<summary><b>Какие плагины подходят?</b></summary>
<br>

64-битные эффекты VST2 и VST3, например бесплатные [ReaPlugs](https://www.reaper.fm/reaplugs/). Инструменты, MIDI и оболочки VST2 вроде Waves не работают.

</details>

<details>
<summary><b>Для разработчиков</b></summary>
<br>

Нужны [Rust](https://rustup.rs) и Visual Studio Build Tools с Windows SDK.

```powershell
cargo test --workspace
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

Чтобы осмотреться и не трогать свой звук, запусти с `--demo`: программа беззвучно прогоняет придуманный звук через настоящую обработку. Картинки на этой странице сделаны именно так.

| Папка | Что в ней |
| --- | --- |
| `crates/simpleeq-core` | Фильтры, лимитер, настройки и общая память между Windows и программой |
| `crates/simpleeq-apo` | Модуль, который работает внутри службы звука Windows |
| `crates/simpleeq-host` | Запуск плагинов VST2 и VST3 |
| `crates/simpleeq-setup` | Подключение к устройствам и возврат всего назад |
| `crates/simpleeq-app` | Окно и всё, что за ним |

[Как это устроено](docs/architecture.md) · [Что изменилось](CHANGELOG.md), обе страницы на английском

</details>

---

<sub>Идея, решения и тестирование: <a href="https://github.com/vladye">vladye</a>. Код: <a href="https://claude.com/claude-code">Claude</a>, искусственный интеллект от Anthropic. Коррекции для наушников взяты из <a href="https://github.com/jaakkopasanen/AutoEq">AutoEq</a>, автор Jaakko Pasanen. Всё остальное записано в <a href="THIRD-PARTY-LICENSES.txt">THIRD-PARTY-LICENSES.txt</a>. <a href="LICENSE">Лицензия MIT</a>. VST является торговой маркой Steinberg Media Technologies GmbH. SimpleEQ не связан со Steinberg или с другими проектами с таким же названием.</sub>
