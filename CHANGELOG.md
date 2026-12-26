# Changelog

## [0.1.1]

- **The code to look for when connecting has a place of its own** in the settings, above the link:
  radio2text shows the same code when you approve the recorder. A Trunk Recorder Pro after 0.8.4
  shows it large, in a box. The Connect button's answer and the plugin's notice say it too.
- **A system's county can be typed by name** ("Fairfax County", or "Arlington"), not only as its
  five-digit code. For DC, the state alone is enough.
- The notice about a system with no location says where to set it: under **Systems** in the plugin's
  settings, **Edit** beside the system.

## [0.1.0]

- Sends a varied sample of your calls to radio2text, as lossless FLAC with the recorder's details of
  each. Encrypted calls and radios' positions are never sent, nor calls recorded while the
  recorder's clock was known to be wrong.
- **Connect to radio2text** connects the recorder with a link to approve: there's no key to copy.
- A digital call's vocoder frames (IMBE, AMBE) go with its audio when the recorder has them, which
  needs a Trunk Recorder Pro with plugin SDK 0.26.0. On an older recorder only the audio is sent.
- Sends only as much as radio2text has room for, and says on its card when it's waiting.
- What's on its way when the recorder stops is sent when it next starts, even if radio2text was hanging.
- The key and the calls go only over `https://` (`http://` is for a server on your own network), and
  redirects aren't followed.
