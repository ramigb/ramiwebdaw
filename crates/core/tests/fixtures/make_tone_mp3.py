#!/usr/bin/env python3
"""Regenerate tests/fixtures/tone.mp3 deterministically, no encoder needed.

`tone.mp3` is a 1 s 440 Hz mono sine at 44.1 kHz / 64 kbps CBR. The
audio frames were encoded once with lamejs and are kept verbatim in
`tone_mp3_body.bin` next to this script; this generator only prepends
a standard Xing/Info+LAME tag frame carrying the encoder delay and
padding counts (the bytes lamejs never wrote), so decoders that honour
gapless tags (symphonia with `enable_gapless`) trim them.

Numbers, per the LAME tag convention symphonia reads:
- 40 audio frames x 1152 samples = 46 080 samples decoded.
- stored enc_delay   = 576   (symphonia adds 529 of decoder delay -> 1 105)
- stored enc_padding = 1 404 (symphonia subtracts 529             ->   875)
- trimmed length     = 46 080 - 1 105 - 875 = 44 100 = exactly 1 s.

Run from anywhere:  python3 make_tone_mp3.py
Writes tone.mp3 next to itself.
"""

from pathlib import Path

HERE = Path(__file__).resolve().parent
BODY = HERE / "tone_mp3_body.bin"
OUT = HERE / "tone.mp3"

NUM_AUDIO_FRAMES = 40          # MPEG-1 L3 frames in the body
SAMPLES_PER_FRAME = 1152       # MPEG-1 Layer III
STORED_DELAY = 576             # LAME tag delay field
STORED_PADDING = 1404          # LAME tag padding field
TAG_FRAME_LEN = 208            # 64 kbps mono @ 44.1 kHz, padding bit clear


def tag_frame() -> bytes:
    # Same header as the body's frames: MPEG-1 Layer III, no CRC,
    # 64 kbps, 44.1 kHz, no padding bit, mono -> frame_size 208.
    frame = bytearray(TAG_FRAME_LEN)
    frame[0:4] = b"\xff\xfb\x50\xc4"
    # Tag id sits right after the 17-byte mono side info (offset 21).
    pos = 4 + 17
    frame[pos:pos + 4] = b"Info"                     # CBR tag id
    pos += 4
    frame[pos:pos + 4] = (0x1).to_bytes(4, "big")    # flags: frames only
    pos += 4
    frame[pos:pos + 4] = NUM_AUDIO_FRAMES.to_bytes(4, "big")
    pos += 4
    # LAME extension (36 bytes): encoder id, revision, lowpass,
    # replay-gain fields, encoding flags, ABR, then the 12+12-bit
    # delay/padding word, then misc..tag-CRC (all zero is fine).
    frame[pos:pos + 9] = b"Lavc60.31"                # Lavc -> no tag CRC
    pos += 9 + 1 + 1 + 4 + 2 + 2 + 1 + 1
    trim = (STORED_DELAY << 12) | STORED_PADDING
    frame[pos:pos + 3] = trim.to_bytes(3, "big")
    # Rest of the frame stays zeroed.
    return bytes(frame)


def main() -> None:
    body = BODY.read_bytes()
    OUT.write_bytes(tag_frame() + body)
    print(f"wrote {OUT} ({TAG_FRAME_LEN + len(body)} bytes)")


if __name__ == "__main__":
    main()
