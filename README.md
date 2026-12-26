# Radio2Text for Trunk Recorder Pro

Sends a varied sample of the calls [Trunk Recorder Pro](https://github.com/TrunkRecorder/trunk-recorder-pro)
records to [Radio2Text](https://radio2text.com), an open dataset for teaching speech-to-text to
understand public safety radio. People listen to the clips there and type what was said.

It's a sample, not a mirror: a few dozen clips wait at a time, and more are sent as those are labeled.

## What it needs

- **A Radio2Text account.** You make one as you connect.
- **Which state each system is in.** A system without one isn't sent from.
- Trunk Recorder Pro 0.8.3 or later. Nothing else to install. Get the version after 0.8.5 when it's out: Radio2Text
  will soon take digital calls only from that one or later, as older ones don't keep what was received.

## Connecting

1. Turn the plugin on and start recording. (Plugins run only while the recorder records.)
2. In its settings, press **Connect to Radio2Text**. A code and a link appear: press **Approve on
   Radio2Text**, sign in, check that the page shows the same code, and say yes. They work for 15
   minutes.
3. Under **Systems**, press **Edit** beside each system and set its **State**. To send nothing from a
   system, turn it off for the plugin with the recorder's own switches, under **Systems** below the
   plugin's settings.

The recorder collects its key itself, and keeps it in the plugin's data folder. If the plugin says
Radio2Text doesn't know its key any more, connect again the same way.

If you can't use the link, add an instance at [radio2text.com/contribute](https://radio2text.com/contribute)
and paste its key into **Instance key**, under **More**.

A newly connected recorder may have to be approved by Radio2Text before anything is sent. The plugin says so
while it waits.

## Settings

| Setting | |
|---|---|
| **Spread clips over** | Hours to take to fill the room Radio2Text has: 12 unless you change it. `0` sends calls as they come. |
| **Loudness is evened out** | Whether your recorder evens out calls' loudness, which is sent with each clip. Turn it off if you turned off the recorder's `normalizeAudio`. |
| **Instance key** | Only if you can't connect with the button. |
| **Server** | Only for testing against another Radio2Text. `https://`, unless it's on your own network. |

For each system, under **Systems** (the plugin lists them itself):

| Setting | |
|---|---|
| **State** | Two letters, like `VA`. |
| **Who uses it** | Fire, EMS, police, transit or aviation, for talkgroups whose name, tag and category don't say. |
| **Talkgroups** | **Every talkgroup**, **Only these** or **All but some**: numbers, ranges (`1000-1099`) and patterns (`507*`). |

## What it sends where

To radio2text.com, and nowhere else, for each call it picks:

- **The audio**, as FLAC (nothing is lost, and it's about half the size of the WAV).
- **What the recorder knows of the call**: its system (names, kind, P25 IDs, state), its
  talkgroup (number, name, description, tag, category), when it began, its frequency, how well it was
  received (signal, noise, voice errors, how far off frequency) and from which of the system's sites, whether it
  was an emergency, why it ended, the talkgroups it was patched with, its pages and other tones, and which
  radios talked when, by number and name.
- **A digital call's voice frames**: what the radios sent before it was made into sound, with the bits as
  they were received and how sure the recorder was of each (from recorders after 0.8.5).
- **What made it**: the versions of the recorder and this plugin, and the recorder's vocoder setting.

When it asks to be connected it sends a name for the recorder: your systems' short names, or the
name of this copy of the plugin. You can change it as you approve.

What it never sends:

- **Encrypted calls**, in whole or in part, even those your recorder has the key to.
- **Where a radio was.** Positions radios send are left out.
- Calls on systems and talkgroups you turned off, and systems with no state. That goes for a call
  already picked too, if you turn its system or talkgroup off before it's sent.
- **Calls recorded while the recorder's clock was known to be wrong**: when they began would be too.

Clips become part of a public dataset, so turn off anything you wouldn't want in one.

## Which calls it picks

Calls that are too short or too long (Radio2Text says; 2 to 30 seconds now), that have no audio, or
that are more than half tones aren't considered. Of the rest:

- **One clip at a time, through the day.** Time is cut into windows, each sending one call. A window
  is as long as it takes to fill the room over 12 hours: about 14 minutes with room for 50, and never
  over half an hour. The very first is a minute, so you see one go soon.
- **The best of each window.** The talkgroup with fewest clips waiting for a label wins; then the one
  sent from least before; then the call with the radio sent least; then the talkgroup sent from
  least at that hour of the day. A dispatch channel that never stops doesn't crowd out the rest.
- **One copy of each.** A transmission recorded from two sites of a system is sent once.

The other calls of the window are marked skipped, **not picked for the sample**. Most calls are:
that's how it's meant to be.

## When Radio2Text has enough

Radio2Text lets each recorder have only so many clips waiting for a label. The plugin asks how much room
there is every few minutes, sends nothing when there's none, and says why on its card. That's not
a fault, and no call is marked failed for it: they're skipped, and sending starts again as clips
are labeled.

If Radio2Text can't be reached, a clip on its way is tried again after 10 seconds, 1 minute, 5
minutes and 15 minutes. Those still on their way when recording stops are sent when it next starts,
even if Radio2Text was hanging. Once it hasn't answered three times in a row no more calls are picked
until it does: they're skipped, **Radio2Text isn't answering**.

The card also shows the clips sent, those waiting, the room left, and the calls skipped by reason.

## Building

```sh
cargo build --release
trunk-pro plugin run ./target/release/radio2text ~/TrunkRecorderPro --settings examples/settings.json
```

That really sends calls, with a real key. To try it without, set **Server** (`server` in the
settings file) to a Radio2Text of your own.

The API it speaks is in Radio2Text's `docs/intake.md`.

## License

MIT.
