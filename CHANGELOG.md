# Changelog

## [0.1.0]

- Sends a varied sample of your calls to radio2text, as lossless FLAC with the recorder's details of
  each. Encrypted calls and radios' positions are never sent.
- **Connect to radio2text** connects the recorder with a link to approve: there's no key to copy.
- A digital call's vocoder frames (IMBE, AMBE) go with its audio when the recorder has them, which
  needs a Trunk Recorder Pro with plugin SDK 0.26.0. On an older recorder only the audio is sent.
- Sends only as much as radio2text has room for, and says on its card when it's waiting.
