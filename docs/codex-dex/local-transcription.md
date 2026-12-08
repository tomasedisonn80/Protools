# Transcribe a selected clip locally

The desktop **Window → Transcript** panel can recognize speech from one selected audio clip. Choose **Transcribe selected clip**. Recognition runs in the background, and the words can be searched, located, corrected or undone with the same tools as imported timed text. **Cancel transcription** discards the pending result. If the clip's source, trim, or existing transcript changes before recognition finishes, run it again on the new clip state.

This workflow uses the optional US English model distributed with PocketSphinx. It sends only the selected source audio span to the local recognizer. It does not upload audio, modify source files, or install a speech model automatically. Set the project's transcription language to `en` or `en-US`. Use clips no longer than three minutes.

## Analyze recording channels independently

For a multichannel clip, enable **Analyze channels separately** before choosing **Transcribe selected clip**. The recognizer analyzes each channel on its own. Search results include the source channel number, starting at 1. Times refer to the same clip timeline even when phrases overlap. Phrase spotting and transcript boundaries follow neighboring words on the same channel. The multichannel recording remains one audio source.

A silent channel does not produce any words. All channel transcripts are committed together and can be undone together. Running mixed or separate recognition again replaces only the transcript for the selected source span.

## Install the optional recognizer

Create a local Python environment and install PocketSphinx. SoundCraft starts Python in isolated mode. Point `SOUNDCRAFT_TRANSCRIPTION_PYTHON` at the interpreter in that environment when launching the desktop app.

```sh
python3 -m venv "$PWD/soundcraft-speech"
"$PWD/soundcraft-speech/bin/python" -m pip install pocketsphinx==5.1.1
export SOUNDCRAFT_TRANSCRIPTION_PYTHON="$PWD/soundcraft-speech/bin/python"
```

On Windows, use `soundcraft-speech\Scripts\python.exe`. A source install may need a C compiler. The optional recognizer and model are not bundled in the SoundCraft download. The package contains permission notices for the recognizer and the US English acoustic model. [PocketSphinx on PyPI](https://pypi.org/project/pocketsphinx/5.1.1/)

## Reproduce the Linux speech test

With the interpreter environment set, generate the original phrase using the FFmpeg Flite source, then run the model-dependent regression.

```sh
ffmpeg -hide_banner -loglevel error -f lavfi \
  -i "flite=text='The quick brown fox jumps over the lazy dog.':voice=slt" \
  -ac 1 -ar 16000 -y /tmp/soundcraft-speech-fixture.wav
SOUNDCRAFT_TEST_SPEECH_WAV=/tmp/soundcraft-speech-fixture.wav \
  cargo test --locked -p soundcraft-ui-egui --lib \
  selected_clip_transcribes_original_speech -- --ignored
```


For the separate-channel test, also synthesize a different phrase and supply both fixtures. The test constructs a single stereo source and independently offsets the second channel.

```sh
ffmpeg -hide_banner -loglevel error -f lavfi \
  -i "flite=text='Please close the door.':voice=slt" \
  -ac 1 -ar 16000 -y /tmp/soundcraft-second-speech-fixture.wav
SOUNDCRAFT_TEST_SPEECH_WAV=/tmp/soundcraft-speech-fixture.wav \
SOUNDCRAFT_TEST_SECOND_SPEECH_WAV=/tmp/soundcraft-second-speech-fixture.wav \
  cargo test --locked -p soundcraft-ui-egui --lib \
  field_recording_transcribes_each_channel -- --ignored
```
