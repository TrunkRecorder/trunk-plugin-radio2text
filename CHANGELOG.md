# Changelog

## [0.2.2]

- **Fixed: after an hour the plugin kept a processor core busy**, even with nothing to do, until it was restarted (#3).

## [0.2.1]

- **Fixed: 0.1.3 and 0.2.0 sent nothing**, and said "an answer that isn't Radio2Text's (duplicate field `instance`)".
  Connecting a recorder failed the same way. (Radio2Text has been changed too, so those versions work again.)

## [0.2.0]

- **More of what the recorder knows goes with each clip**: pages and other tones, emergencies, patched talkgroups,
  the site it was heard from, how far off frequency, when and why it ended, when each radio began, and the versions
  of the recorder and plugin.
- **Digital calls will soon need the Trunk Recorder Pro after 0.8.5**, which keeps the voice frames as they were
  received. Until Radio2Text asks for them nothing changes. After that, calls from an older recorder are skipped:
  **needs a newer Trunk Recorder Pro**.

## [0.1.3]

- **A system has one switch, the recorder's.** The plugin's own On/Off beside each system is gone: turn a
  system off for the plugin under **Systems**, below its settings.
- **Radio2Text calls a connected recorder an instance**, not a site, which is what a system's towers are
  called. **Site key** is now **Instance key**. Needs nothing from you.
- **A recorder connects under its own name**: its **Recorder name** in Setup, with a Trunk Recorder Pro
  from 0.8.5. Before, it was named after its systems.

## [0.1.2]

- **Connect to Radio2Text is greyed once the recorder is connected** (in a Trunk Recorder Pro after
  0.8.4). It comes back if Radio2Text stops knowing the recorder's key.
- The name is written Radio2Text, which is easier to read.

## [0.1.1]

- **The code to look for when connecting has a place of its own** in the settings, above the link:
  Radio2Text shows the same code when you approve the recorder. A Trunk Recorder Pro after 0.8.4
  shows it large, in a box. The Connect button's answer and the plugin's notice say it too.
- **A system needs only its state.** The county is no longer asked for or sent.
- The notice about a system with no state says where to set it: under **Systems** in the plugin's
  settings, **Edit** beside the system.

## [0.1.0]

- Sends a varied sample of your calls to Radio2Text, as lossless FLAC with the recorder's details of
  each. Encrypted calls and radios' positions are never sent, nor calls recorded while the
  recorder's clock was known to be wrong.
- **Connect to Radio2Text** connects the recorder with a link to approve: there's no key to copy.
- A digital call's vocoder frames (IMBE, AMBE) go with its audio when the recorder has them, which
  needs a Trunk Recorder Pro with plugin SDK 0.26.0. On an older recorder only the audio is sent.
- Sends only as much as Radio2Text has room for, and says on its card when it's waiting.
- What's on its way when the recorder stops is sent when it next starts, even if Radio2Text was hanging.
- The key and the calls go only over `https://` (`http://` is for a server on your own network), and
  redirects aren't followed.
