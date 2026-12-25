from typing import Protocol

__version__: str

class Source(Protocol):
    """Anything that audio can be read from, like a file opened with `open(path, "rb")` or `io.BytesIO`."""

    def read(self, size: int, /) -> bytes:
        """
        Get up to `size` bytes, waiting until there are any. Returning nothing means that the audio has ended.

        If the source also has a `seekable` method that returns `True`, it must have a `seek` method like files do.
        """

class UnsupportedAudioError(Exception):
    """Raised when audio can't be converted."""

class Encoder:
    """Converts audio into Opus packets, each containing 20 milliseconds of audio."""

    def __init__(self, source: Source, *, bitrate: int = 96_000, channels: int = 2, volume: float = 1.0) -> None:
        """
        Create an encoder. Nothing is read from the source until `read` is called, except for its size if it's seekable.

        Parameters
        ----------
        source : Source
            Where to read the audio from.
        bitrate : int
            The bitrate of the Opus packets, in bits per second.
        channels : int
            `1` for mono or `2` for stereo.
        volume : float
            The volume, where `1.0` leaves it as it is.

        Raises
        ------
        ValueError
            If `bitrate` isn't between `6000` and `510000`, `channels` isn't `1` or `2`, or `volume` isn't positive.
        """

    @property
    def volume(self) -> float:
        """The volume. Changing it only affects audio that hasn't been read yet."""

    @volume.setter
    def volume(self, volume: float) -> None: ...

    def read(self, count: int = 50) -> list[bytes]:
        """
        Get the next packets. This blocks while reading from the source, so call it outside of the event loop.

        Parameters
        ----------
        count : int
            The most packets to return.

        Returns
        -------
        list[bytes]
            The Opus packets. Fewer than `count` means that the audio has ended.

        Raises
        ------
        UnsupportedAudioError
            If the audio can't be converted.
        """


class VolumeFilter:
    """Changes the volume of Opus packets, each containing 20 milliseconds of audio."""

    def __init__(self, *, bitrate: int = 96_000, channels: int = 2, volume: float = 1.0) -> None:
        """
        Create a filter. Use one for each stream, since every packet depends on the ones before it.

        Parameters
        ----------
        bitrate : int
            The bitrate of the new packets, in bits per second.
        channels : int
            `1` for mono or `2` for stereo.
        volume : float
            The volume, where `1.0` leaves it as it is.

        Raises
        ------
        ValueError
            If `bitrate` isn't between `6000` and `510000`, `channels` isn't `1` or `2`, or `volume` isn't positive.
        """

    @property
    def volume(self) -> float:
        """The volume. Changing it affects the next packet."""

    @volume.setter
    def volume(self, volume: float) -> None: ...

    def process(self, packet: bytes) -> bytes:
        """
        Change the volume of the next packet. This is quick enough to call from the event loop.

        Parameters
        ----------
        packet : bytes
            The Opus packet.

        Returns
        -------
        bytes
            The new Opus packet.

        Raises
        ------
        UnsupportedAudioError
            If the packet is damaged, or doesn't contain 20 milliseconds of audio.
        """
