# Performance

Measured on 2026-12-28 on one computer: Ryzen 5 8400F (6 cores), 32 GB, Windows 11,
release build, 6 threads. Processor only unless stated. Nothing here is a promise for other hardware.

## A session

From `app/tests/end_to_end.rs`, with recorded speech played at normal speed.

| Step | Time |
|---|---|
| Start of the program | 18-22 ms |
| Shortcut to visible indicator | 3-19 ms |
| Shortcut to listening, recorded speech | 27-52 ms |
| Opening the real default microphone (10 times) | 38-62 ms |
| Automatic stop to text ready, Balanced | 4 ms |
| Automatic stop to text typed, Balanced | 522 ms |
| Second press in mid-sentence to text typed, Fast | 398-402 ms |

Most of the last two is the test window answering slowly when asked about its text
field. A real app in the foreground answered in 3-5 ms, 20-27 ms the first time.

Text is ready at once after an automatic stop because recognition starts 0.4 s into the
pause. The pause itself (1.5 s by default) comes on top.

## Models

12 English and 12 Serbian read sentences from FLEURS, 4-17 s long. Word error rate (WER)
on so few clips is a rough guide. "Window" is how much audio the encoder looks at: the
full 30 s, or the clip plus 2.6 s (`+128`).

| Model | Window | WER en | WER sr | Median en | Median sr |
|---|---|---|---|---|---|
| Fast, base q5_1 | full | 10.6% | 61.7% | 0.73 s | 0.83 s |
| Fast, base q5_1 | +128 | 13.6% | 61.3% | 0.32 s | 0.41 s |
| small q5_1 | full | 8.7% | 37.8% | 2.80 s | 3.01 s |
| small q5_1 | +128 | 8.7% | 34.7% | 1.10 s | 1.46 s |
| **Balanced, small q8_0** | +128 | 8.7% | 37.4% | 0.78 s | 0.93 s |

Large v3 turbo q8_0 (Accurate), first 4 Serbian clips only:

| Window | WER sr | Median |
|---|---|---|
| full | 15.7% | 8.85 s |
| +800 | 17.1% | 8.38 s |
| +400 | 22.9% | 5.77 s |

So Fast and Balanced use the fitted window, and Accurate the full one. Over all 12
English clips, with `+128`, Accurate had 4.2% WER.

## Graphics card

RTX 4080 over Vulkan, the same 24 clips, always with the full window.

| Model | WER en | WER sr | Median en | Median sr | Worst |
|---|---|---|---|---|---|
| Balanced | 8.7% | 36.0% | 0.09 s | 0.14 s | 0.21 s |
| **Accurate** | 4.2% | 16.7% | 0.09 s | 0.12 s | 0.16 s |

- Loading takes 0.7 s (Balanced) or 1.7 s (Accurate), including a short trial run.
- The first use ever by a program takes 8-14 s, because the driver prepares its shaders.
  Choosing a model in setup or settings does this ahead of time. It may be needed again
  after a driver update.
- Accurate uses about 1.1 GB of graphics memory while loaded.

## Typing along

`examples/live.rs`, Balanced, 5 English and 4 Serbian clips. The margin is the number of
newest words held back. With 2, the result was as good as recognizing everything at the
end (7.8% en, 32.9% sr); with 1, Serbian was slightly worse (34.3%). The Fast model typed
one wrong word in the end-to-end clip that it gets right with the whole sentence.

## Automatic stop

`examples/endpoint.rs`, 24 clips with silence appended: with 1.5 s all of them ended, none
more than 1.1 s before the end of the clip. Read sentences have fewer thinking pauses than
dictation.

## Settings window and menu

Longest time the window did not respond after a click, one run on 2026-12-28:

| Action | Before | Now |
|---|---|---|
| Change the page | 25-47 ms | 11-19 ms |
| Recognition page, first time | 153 ms | 23 ms |
| Flip a switch | 17 ms | 5 ms |
| Tray click to menu | 34 ms | 12 ms |

## Idle

Windows process counters. Model not loaded, 20 s without input: 3.1 MB private
memory, 15.9 MB working set, 0 ms processor time.

After the graphics card was used and the model unloaded: 78.9 MB private memory, 82.9 MB
working set, 0 ms processor time. The driver stays loaded until Voxrilo quits. This is over
the target of 50 MB; choosing "Run on: Processor" avoids it.

The program is 46 MB, 14 MB zipped. Most of it is shaders.
