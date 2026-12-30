# How SimpleEQ works

SimpleEQ has two halves: a small module inside Windows, and the app.

```text
 programs ──► Windows audio service ─────────────────────────────► headphones
              │  SimpleEQ's module:  gain ► equalizer ► ┐  ┌ ► limiter
              │                                       ▼  │
              └──────────────── shared memory ────── plugins (in the app)
```

A microphone takes the same path the other way round, from the device to the programs.

## The module

`simpleeq-apo` is an audio processing object (APO). Windows loads it into its audio service, `audiodg.exe`, for every
device that you switched on. It sits in the endpoint stage: once per device, after all other effects. Where Windows
does not run it there, the setup tries the mode stage and then the stream stage.

It does the equalizer and the limiter itself and stays deliberately small:

- It reads no files and has no settings. All it knows is what the running app writes to the shared memory.
- The app gives a sign of life several times a second. If that stops for 1.5 seconds, the sound passes through
  unchanged. So a closed, killed or frozen app can never leave SimpleEQ running unnoticed.
- The audio path does not allocate memory and takes no locks. A panic is caught and turns into silence for one block,
  then plain pass-through.
- It runs with more rights than the app does, so it treats everything in the shared memory as untrusted.

## Plugins without delay

Plugins run in the app. That keeps a faulty plugin out of the audio service, but the sound has to make a round trip
between two processes. For each block of 10 ms the module:

1. writes the equalized sound to the shared memory and wakes the app,
2. waits for the plugins, for at most 40% of the block,
3. plays the result, or the sound without plugins if they were late.

So plugins add no delay beyond their own. After three late blocks in a row the module stops waiting and tries again
only now and then, so a hung app costs nothing. For very heavy plugins, *Extra time for heavy plugins* in Settings
gives them a whole block, at the price of 10 ms.

## Setup

`simpleeq-setup` writes the module to `C:\Program Files\SimpleEQ`, registers it, and adds it to the `FxProperties` of the
chosen devices. Before it changes a value it saves the old one under `HKLM\SOFTWARE\SimpleEQ`. A change that fails half
way is rolled back, and removing SimpleEQ restores every value exactly, while leaving alone whatever other programs have
changed since.

Afterwards it plays silence, or opens the microphone for a moment, to check that Windows really runs the module.

## Where things are

| What | Where |
| --- | --- |
| Settings and profiles | `%ProgramData%\SimpleEQ\settings.json` |
| The module | `C:\Program Files\SimpleEQ\simpleeq_apo.dll` |
| Backups of changed values | `HKLM\SOFTWARE\SimpleEQ\Backup` |
