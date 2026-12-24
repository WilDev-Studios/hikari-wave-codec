# hikari-wave-codec

Converts audio into Opus packets for [hikari-wave](https://github.com/WilDev-Studios/hikari-wave), without FFmpeg.

It reads MP3, AAC-LC (including M4A), FLAC, WAV, Ogg (Opus/Vorbis), and WebM (Opus/Vorbis), from files or endless streams.

## Usage

Most people only need `hikari-wave`, which uses this by itself. To use it directly:

```python
from hikariwave_codec import Encoder

with open("song.mp3", "rb") as file:
    encoder = Encoder(file, bitrate=96_000, channels=2, volume=1.0)

    while packets := encoder.read(50):
        ...  # Up to 50 Opus packets, each containing 20 milliseconds of audio
```

`read` waits for the source, so call it outside of the event loop, like with `asyncio.to_thread`.

## Development

You need [Rust](https://rustup.rs), CMake, and a C compiler. FFmpeg is only used by the tests.

```bash
pip install maturin pytest
maturin develop --release
pytest
```
