"""Tests for changing the volume of Opus packets. The ones that need FFmpeg are skipped without it."""

from __future__ import annotations

import io
import math

import pytest
from test_codec import make_wav, measure, needs_ffmpeg, read_all

from hikariwave_codec import Encoder, UnsupportedAudioError, VolumeFilter


@needs_ffmpeg
@pytest.mark.parametrize("volume,channels", [(0.5, 2), (1.0, 2), (1.5, 2), (0.5, 1)])
def test_volume_filter(volume, channels):
    volume_filter = VolumeFilter(channels=channels, volume=volume)
    packets = [volume_filter.process(packet) for packet in read_all(Encoder(io.BytesIO(make_wav(2.0))))]
    assert len(packets) == 100

    loudness, frequency = measure(packets, channels)
    assert loudness == pytest.approx(volume / 2, rel=0.05)
    assert frequency == pytest.approx(440, abs=3)


@needs_ffmpeg
def test_volume_filter_can_change_partway():
    volume_filter = VolumeFilter(volume=0.0)
    packets = read_all(Encoder(io.BytesIO(make_wav(3.0))))
    quiet = [volume_filter.process(packet) for packet in packets[:75]]
    volume_filter.volume = 1.0
    loud = [volume_filter.process(packet) for packet in packets[75:]]

    assert volume_filter.volume == 1.0
    assert measure(quiet)[0] < 0.001
    assert measure(quiet + loud)[0] == pytest.approx(0.5 * math.sqrt(0.5), rel=0.05)


def test_volume_filter_refuses_other_audio():
    volume_filter = VolumeFilter()

    for packet in (b"", b"not opus", b"\x00\x00"):
        with pytest.raises(UnsupportedAudioError):
            volume_filter.process(packet)

    # It still works afterwards
    assert volume_filter.process(b"\xF8\xFF\xFE")

    for settings in ({"bitrate": 1}, {"channels": 3}, {"volume": -1.0}):
        with pytest.raises(ValueError):
            VolumeFilter(**settings)