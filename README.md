<p align="center">
  <img src="docs/images/logo.png" width="84" alt="">
</p>

<h1 align="center">SimpleEQ</h1>

<p align="center">
  A simple equalizer for everything you hear and say on Windows 11.<br>
  Headphones, microphone and your own VST plugins. Free, open source, one file.
</p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/vladye/SimpleEQ?label=version&color=555" alt="Version"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-555" alt="MIT licence"></a>
  <img src="https://img.shields.io/badge/Windows-11-555" alt="Windows 11">
</p>

<p align="center">
  <a href="../../releases/latest/download/SimpleEQ.exe"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/download-dark.en.svg"><img src="docs/images/download-light.en.svg" alt="Download for Windows" height="52"></picture></a><br>
  <sub>One file, no installer, no account</sub>
</p>

<p align="center"><sub><b>English</b> &nbsp;·&nbsp; <a href="README.uk.md">Українська</a> &nbsp;·&nbsp; <a href="README.ru.md">Русский</a></sub></p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/window-dark.en.png">
    <img src="docs/images/window-light.en.png" width="100%" alt="The window of SimpleEQ: the equalizer graph with the live spectrum, Gain, and three plugins on the right">
  </picture>
</p>

## What is inside

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/tile-eq.en.png" width="100%" alt="The equalizer graph with its points"><br>
      <b>Equalizer on a graph</b><br>
      Up to 64 points. Drag them, or type exact numbers.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/tile-plugins.en.png" width="100%" alt="Three plugins in a chain"><br>
      <b>Your own plugins</b><br>
      VST2 and VST3 in a chain. Every program hears them.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/tile-headphones.en.png" width="100%" alt="Searching for a headphone model"><br>
      <b>Headphone correction</b><br>
      Type your model and choose it. About 6,000 of them, from AutoEq.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/tile-looks.en.png" width="100%" alt="The program half black, half white"><br>
      <b>Black or white</b><br>
      And in English, Ukrainian or Russian.
    </td>
  </tr>
</table>

Microphone and headphones are set up separately. Each has its own profiles, and SimpleEQ remembers them for every device. The graph shows the sound before and after, every change can be undone, and you can hear yourself.

## Start

1. **[Download](../../releases/latest/download/SimpleEQ.exe)** `SimpleEQ.exe` and put it where it can stay.
2. **Start it.** If Windows says it "protected your PC", press **More info**, then **Run anyway**. SimpleEQ is not signed, because a certificate costs money.
3. **Press Connect**, switch on your microphone and press **Apply**. For headphones do the same on the **Output** page. Windows asks for permission, and the sound stops for a few seconds.

To have SimpleEQ work after every restart, switch on **Start with Windows** in **Settings**: without the program running, your sound passes unchanged.

> [!NOTE]
> The first version, tested on one Windows 11 PC so far. If something does not work, please [write about it](../../issues).

## Questions

<details>
<summary><b>I know nothing about sound. Where do I start?</b></summary>
<br>

**Headphones:** on **Output** press **Headphone correction** and type your model. That is all.

**Microphone:** on **Input** press **One point** and choose **High-pass** for it at about 80 Hz: rumble and knocks on the desk get quieter. If your voice is too quiet, turn **Gain** up a little. **Before / after** shows what has changed, and the headphones button lets you hear it.

</details>

<details>
<summary><b>How do I remove noise from the microphone?</b></summary>
<br>

SimpleEQ has no noise removal of its own. Add a free plugin for it, for example [RNNoise](https://github.com/werman/noise-suppression-for-voice): press **Add a plugin**, choose its folder once, and then the plugin. For a compressor or a gate take the free [ReaPlugs](https://www.reaper.fm/reaplugs/).

</details>

<details>
<summary><b>Is it safe?</b></summary>
<br>

The code is open. SimpleEQ does not record your sound or send it anywhere. It goes online only once a day, to ask GitHub for a new version, and you can switch that off.

Two things to know first. It needs administrator rights to connect to a device. And it changes a Windows setting (`DisableProtectedAudioDG`) so that Windows loads sound effects without a Microsoft signature. While it is on, some copy-protected films or music may refuse to play.

</details>

<details>
<summary><b>Does it add delay or slow down the PC?</b></summary>
<br>

The equalizer adds no delay. A plugin may have a delay of its own, and the setting **Extra time for heavy plugins** adds 10 ms. On a fast desktop PC the work on the sound took about 1% of one processor core. The open window needs more for its moving graph, so close it while you play: SimpleEQ goes on in the tray. The bottom right corner shows delay and load on your PC.

</details>

<details>
<summary><b>They hear no difference in Discord</b></summary>
<br>

Choose the same microphone in Discord that you switched on in SimpleEQ. If your voice sounds strange, switch off Discord's own noise removal, so that two of them do not work at once. Programs that go around Windows effects, such as ASIO music programs or players in exclusive mode, do not pass through SimpleEQ.

</details>

<details>
<summary><b>In which order does it work?</b></summary>
<br>

Equalizer and **Gain**, then your plugins from top to bottom. At the end a guard keeps the sound from clipping.

</details>

<details>
<summary><b>How do I update it?</b></summary>
<br>

Press **Update** in **Settings** when a small dot appears there. SimpleEQ fetches the new version, replaces itself and starts again. No new file appears: the same `SimpleEQ.exe` is updated where it is, and your profiles stay. The version is written in **Settings**.

</details>

<details>
<summary><b>How do I turn it off or remove it?</b></summary>
<br>

**Quit** in **Settings** stops it, and within two seconds your sound is as it was. To remove everything, press **Remove…** next to *Remove SimpleEQ from Windows*, then **Quit**, and delete the file. Your profiles stay in `C:\ProgramData\SimpleEQ`.

</details>

<details>
<summary><b>Which plugins work?</b></summary>
<br>

64-bit VST2 and VST3 effects, for example the free [ReaPlugs](https://www.reaper.fm/reaplugs/). Instruments, MIDI tools and Waves-style VST2 shells do not.

</details>

<details>
<summary><b>For developers</b></summary>
<br>

You need [Rust](https://rustup.rs) and the Visual Studio Build Tools with the Windows SDK.

```powershell
cargo test --workspace
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

Start it with `--demo` to look around without touching your sound: it plays made-up sound through the real processing, silently. The pictures on this page were made that way.

| Folder | What is in it |
| --- | --- |
| `crates/simpleeq-core` | Filters, limiter, settings, and the shared memory between Windows and the app |
| `crates/simpleeq-apo` | The module that runs inside the Windows audio service |
| `crates/simpleeq-host` | VST2 and VST3 hosting |
| `crates/simpleeq-setup` | Connecting to devices and undoing it again |
| `crates/simpleeq-app` | The window and everything behind it |

[How it works](docs/architecture.md) · [What has changed](CHANGELOG.md)

</details>

---

<sub>Idea, decisions and testing: <a href="https://github.com/vladye">vladye</a>. Code: <a href="https://claude.com/claude-code">Claude</a>, an AI by Anthropic. Headphone corrections come from <a href="https://github.com/jaakkopasanen/AutoEq">AutoEq</a> by Jaakko Pasanen. Everything else is listed in <a href="THIRD-PARTY-LICENSES.txt">THIRD-PARTY-LICENSES.txt</a>. <a href="LICENSE">MIT licence</a>. VST is a trademark of Steinberg Media Technologies GmbH. SimpleEQ is not connected with Steinberg, or with other projects of the same name.</sub>
