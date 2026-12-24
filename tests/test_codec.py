"""Tests for converting audio. The ones that need FFmpeg are skipped without it."""

from __future__ import annotations

import array
import io
import math
import shutil
import struct
import subprocess
import threading
import time
import wave

import pytest

from hikariwave_codec import Encoder, UnsupportedAudioError

needs_ffmpeg = pytest.mark.skipif(shutil.which("ffmpeg") is None, reason="FFmpeg isn't installed")


def make_wav(seconds=1.0, *, rate=48_000, channels=2, frequency=440, amplitude=0.5):
    samples = array.array("h", (
        int(amplitude * 32767 * math.sin(2 * math.pi * frequency * number / rate))
        for number in range(int(seconds * rate)) for _ in range(channels)
    ))
    file = io.BytesIO()

    with wave.open(file, "wb") as wav:
        wav.setnchannels(channels)
        wav.setsampwidth(2)
        wav.setframerate(rate)
        wav.writeframes(samples.tobytes())

    return file.getvalue()


def with_size(wav, size):
    """Change how much audio a WAV file says it has."""

    return wav[:4] + struct.pack("<I", min(size + 36, 0xFFFFFFFF)) + wav[8:40] + struct.pack("<I", size)


def read_all(encoder, count=50):
    packets = []

    while new := encoder.read(count):
        packets += new

    return packets


def ffmpeg(*options, data=None):
    return subprocess.run(
        ["ffmpeg", "-loglevel", "error", *options], input=data, check=True, stdout=subprocess.PIPE,
    ).stdout


def convert(wav, name, options, tmp_path):
    path = tmp_path / name
    ffmpeg("-i", "pipe:0", *options, str(path), data=wav)
    return path.read_bytes()


def crc(data):
    value = 0

    for byte in data:
        value ^= byte << 24

        for _ in range(8):
            value = (value << 1 ^ (0x04C11DB7 if value & 0x80000000 else 0)) & 0xFFFFFFFF

    return value


def to_ogg(packets, channels=2):
    """Put packets in a file that FFmpeg can read."""

    head = struct.pack("<8sBBHIhB", b"OpusHead", 1, channels, 0, 48_000, 0, 0)
    tags = struct.pack("<8sII", b"OpusTags", 0, 0)
    ogg = bytearray()

    for number, packet in enumerate([head, tags, *packets]):
        flags = 2 if number == 0 else 4 if number == len(packets) + 1 else 0
        position = max(0, number - 1) * 960
        page = struct.pack("<4sBBqIII", b"OggS", 0, flags, position, 1, number, 0)
        sizes = b"\xFF" * (len(packet) // 255) + bytes([len(packet) % 255])
        page = bytearray(page + bytes([len(sizes)]) + sizes + packet)
        page[22:26] = struct.pack("<I", crc(page))
        ogg += page

    return bytes(ogg)


def measure(packets, channels=2):
    """Get the loudness and frequency of the first channel, ignoring the start and end."""

    pcm = ffmpeg("-i", "pipe:0", "-f", "s16le", "-ac", str(channels), "pipe:1", data=to_ogg(packets, channels))
    samples = array.array("h", pcm)[::channels][9_600:-9_600]
    loudness = math.sqrt(sum(sample * sample for sample in samples) / len(samples)) / 32767 * math.sqrt(2)
    crossings = sum(before < 0 <= after for before, after in zip(samples, samples[1:]))
    return loudness, crossings / (len(samples) / 48_000)


class Stream:
    """A source that can't seek, like a web radio."""

    def __init__(self, data, size=1_000):
        self.data = io.BytesIO(data)
        self.size = size
        self.reads = 0

    def read(self, size):
        self.reads += 1
        return self.data.read(min(size, self.size))


@pytest.mark.parametrize("seconds,expected", [(1.0, 50), (0.01, 1), (0.021, 2)])
def test_packets_are_20_milliseconds(seconds, expected):
    packets = read_all(Encoder(io.BytesIO(make_wav(seconds))))
    assert len(packets) == expected

    # Fullband CELT, 20 ms, stereo, one frame
    assert all(packet[0] & 0b111 == 0b100 for packet in packets)


def test_reads_the_requested_amount():
    encoder = Encoder(io.BytesIO(make_wav(1.0)))
    assert [len(encoder.read(count)) for count in (1, 7, 30, 50, 50)] == [1, 7, 30, 12, 0]


@pytest.mark.parametrize("size", [1, 1_000])
def test_streams_match_files(size):
    wav = make_wav(0.3)
    assert read_all(Encoder(Stream(wav, size))) == read_all(Encoder(io.BytesIO(wav)))


def test_only_reads_what_it_needs():
    source = Stream(make_wav(20.0))
    encoder = Encoder(source)
    assert source.reads == 0

    encoder.read(1)
    assert source.data.tell() < 200_000


def test_endless_stream():
    class Radio:
        header = with_size(make_wav(0.0), 0xFFFFFFFF)

        def read(self, size):
            data, self.header = self.header[:size], self.header[size:]
            return data or bytes(size)

    encoder = Encoder(Radio())
    assert all(len(encoder.read(500)) == 500 for _ in range(10))


def test_other_threads_run_while_waiting():
    waiting, resume = threading.Event(), threading.Event()

    class Slow(Stream):
        def read(self, size):
            waiting.set()
            resume.wait(5)
            return super().read(size)

    encoder = Encoder(Slow(make_wav(0.1)))
    results = []
    thread = threading.Thread(target=lambda: results.extend(read_all(encoder)))
    thread.start()

    assert waiting.wait(5)
    encoder.volume = 0.5
    resume.set()
    thread.join(5)
    assert len(results) == 5


@pytest.mark.parametrize("data", [b"", b"not audio" * 1_000, make_wav(0.0), b"\0" * 5_000_000])
def test_unsupported_audio(data):
    for source in (io.BytesIO(data), Stream(data)):
        encoder = Encoder(source)

        with pytest.raises(UnsupportedAudioError):
            encoder.read()

        assert encoder.read() == []


@pytest.mark.parametrize("fail_after", [0, 5])
def test_source_errors_are_passed_on(fail_after):
    class Broken(Stream):
        def read(self, size):
            if self.reads == fail_after:
                raise ConnectionResetError("dropped")

            return super().read(size)

    encoder = Encoder(Broken(make_wav(5.0)))

    with pytest.raises(ConnectionResetError, match="dropped"):
        read_all(encoder)


@pytest.mark.parametrize("result", ["text", None, b"\0" * 1_000_000])
def test_invalid_reads(result):
    class Invalid:
        def read(self, _):
            return result

    with pytest.raises((TypeError, ValueError)):
        Encoder(Invalid()).read()


@pytest.mark.parametrize("settings", [
    {"bitrate": 5_999}, {"bitrate": 510_001}, {"channels": 0}, {"channels": 3},
    {"volume": -1.0}, {"volume": math.nan}, {"volume": math.inf},
])
def test_invalid_settings(settings):
    with pytest.raises(ValueError):
        Encoder(io.BytesIO(), **settings)


def test_bitrate():
    noise = bytes((number * number * 7919 >> 5) % 256 for number in range(48_000 * 4 * 2))
    wav = with_size(make_wav(0.0), len(noise)) + noise

    for bitrate in (16_000, 96_000, 256_000):
        packets = read_all(Encoder(io.BytesIO(wav), bitrate=bitrate))

        # Opus may use more for audio as difficult as noise
        assert 0.75 < sum(map(len, packets)) * 8 / 2 / bitrate < 1.6


@needs_ffmpeg
@pytest.mark.parametrize("rate", [8_000, 11_025, 22_050, 44_100, 48_000, 88_200, 96_000, 192_000])
def test_sample_rates(rate):
    loudness, frequency = measure(read_all(Encoder(io.BytesIO(make_wav(2.0, rate=rate)))))
    assert loudness == pytest.approx(0.5, rel=0.03)
    assert frequency == pytest.approx(440, rel=0.01)


@needs_ffmpeg
@pytest.mark.parametrize("volume,expected", [(0.0, 0.0), (0.5, 0.25), (1.0, 0.5), (1.5, 0.75)])
def test_volume(volume, expected):
    loudness, _ = measure(read_all(Encoder(io.BytesIO(make_wav(2.0)), volume=volume)))
    assert loudness == pytest.approx(expected, rel=0.03, abs=0.001)


@needs_ffmpeg
@pytest.mark.parametrize("before", [1, 2])
@pytest.mark.parametrize("after", [1, 2])
def test_channels(before, after):
    packets = read_all(Encoder(io.BytesIO(make_wav(2.0, channels=before)), channels=after))
    assert all(bool(packet[0] & 0b100) == (after == 2) for packet in packets)

    loudness, _ = measure(packets, after)
    assert loudness == pytest.approx(0.5, rel=0.03)


FORMATS = [
    ("audio.mp3", ()),
    ("audio.aac", ()),
    ("audio.m4a", ("-c:a", "aac")),
    ("faststart.m4a", ("-c:a", "aac", "-movflags", "faststart")),
    ("audio.flac", ()),
    ("audio.wav", ()),
    ("float.wav", ("-c:a", "pcm_f32le")),
    ("opus.ogg", ("-c:a", "libopus")),
    ("vorbis.ogg", ("-c:a", "libvorbis")),
    ("opus.webm", ("-c:a", "libopus")),
    ("vorbis.webm", ("-c:a", "libvorbis")),
    ("surround.flac", ("-af", "pan=5.1|FL=c0|FR=c0|FC=0*c0|LFE=0*c0|BL=0*c0|BR=0*c0")),
]


@needs_ffmpeg
@pytest.mark.parametrize("rate", [44_100, 48_000])
@pytest.mark.parametrize("name,options", FORMATS)
def test_formats(tmp_path, name, options, rate):
    if "opus" in name:
        rate = 48_000

    data = convert(make_wav(2.0, rate=rate), name, options, tmp_path)
    packets = read_all(Encoder(io.BytesIO(data)))
    assert len(packets) == pytest.approx(100, abs=6)

    loudness, frequency = measure(packets)
    expected = 0.5 / (1 + 2 * math.sqrt(0.5)) if "surround" in name else 0.5
    assert loudness == pytest.approx(expected, rel=0.06)
    assert frequency == pytest.approx(440, rel=0.01)

    # Everything but this one can be streamed, since its index is at the end
    if name != "audio.m4a":
        assert len(read_all(Encoder(Stream(data)))) == len(packets)


@needs_ffmpeg
@pytest.mark.parametrize("name,options", [
    ("audio.mp3", ()),
    ("audio.aac", ()),
    ("opus.ogg", ("-c:a", "libopus")),
    ("vorbis.ogg", ("-c:a", "libvorbis")),
])
def test_radio_changing_songs(tmp_path, name, options):
    first = convert(make_wav(1.0), name, options, tmp_path)
    (tmp_path / name).unlink()
    second = convert(make_wav(1.0, frequency=880), name, options, tmp_path)

    # The first MP3 frame says how long the song is, but stations don't send it when joining partway
    if name.endswith(".mp3"):
        first = first[1_000:]

    packets = read_all(Encoder(Stream(first + second)))
    assert len(packets) == pytest.approx(100, abs=10)
    assert measure(packets[60:])[1] == pytest.approx(880, rel=0.02)


@needs_ffmpeg
def test_joining_a_radio_partway(tmp_path):
    data = convert(make_wav(3.0), "audio.mp3", (), tmp_path)
    assert len(read_all(Encoder(Stream(data[len(data) // 2 + 123:])))) > 60


@needs_ffmpeg
def test_damaged_audio_is_skipped(tmp_path):
    data = bytearray(convert(make_wav(3.0), "audio.mp3", (), tmp_path))
    data[len(data) // 2:len(data) // 2 + 500] = b"\x55" * 500
    assert len(read_all(Encoder(io.BytesIO(data)))) > 130


@needs_ffmpeg
def test_faster_than_real_time(tmp_path):
    data = convert(make_wav(20.0, rate=44_100), "audio.mp3", (), tmp_path)
    start = time.perf_counter()
    read_all(Encoder(io.BytesIO(data)))
    assert time.perf_counter() - start < 10
