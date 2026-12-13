"""Download the data openWakeWord's training needs into WORK/data.

Runs inside the training container (Dockerfile). Every download is pinned to a
revision and, where the host publishes one, a sha256; a finished step is not
repeated, so the script can be run again after an interruption.

- Room impulse responses (MIT), to make the synthetic voices sound like a room.
- Background audio: shards of AudioSet's balanced set (10 s clips of speech,
  music and noise), resampled to 16 kHz WAV, mixed under the synthetic voices.
- Precomputed features: about 2000 hours of ACAV100M as negatives (17 GB), and
  about 11 hours for the false-wake rate during training (185 MB).

openWakeWord's notebook takes background audio from the Free Music Archive
too; that dataset now needs a loading script, so AudioSet stands in for it.
"""

import argparse
import hashlib
import io
import sys
import urllib.request
from math import gcd
from pathlib import Path

import numpy as np
import pyarrow.parquet as pq
import soundfile
from huggingface_hub import hf_hub_download, snapshot_download
from scipy.io import wavfile
from scipy.signal import resample_poly

HF = "https://huggingface.co/datasets"
FEATURES_REPO = "davidscripka/openwakeword_features"
FEATURES_REV = "985bf1b47e7f19c07741af82bfe32d5a9dc56096"
ACAV = ("openwakeword_features_ACAV100M_2000_hrs_16bit.npy",
        "721a66d0682c65a1b5c1da0aa109409cede1d20e28b15235c344b000cbb7654f")
VALIDATION = ("validation_set_features.npy",
              "a56a8a0f8e0efb91900acc6de4c0cdf4c564842e8475a7d49b36c039e17a690f")
RIR_REPO = "davidscripka/MIT_environmental_impulse_responses"
RIR_REV = "b824a1ef2821f112fda0b9cb26e4278c62b425bb"
AUDIOSET_REPO = "agkphysics/AudioSet"
AUDIOSET_REV = "0c609e8302cf139307f639c57652032af0a88041"
AUDIOSET_SHARDS = 38
RATE = 16000


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def fetch(url: str, dest: Path, sha256: str) -> None:
    """Download url to dest, resuming a partial download, and check its sha256."""
    if dest.exists():
        return
    part = dest.with_name(dest.name + ".part")
    have = part.stat().st_size if part.exists() else 0
    request = urllib.request.Request(url, headers={"Range": f"bytes={have}-"} if have else {})
    with urllib.request.urlopen(request, timeout=60) as response:
        if have and response.status != 206:
            have = 0  # the server ignored the range: start over
        with part.open("ab" if have else "wb") as out:
            total = have + int(response.headers.get("Content-Length", 0))
            done = have
            while block := response.read(1 << 22):
                out.write(block)
                done += len(block)
                print(f"\r  {dest.name}: {done >> 20} of {total >> 20} MiB", end="", file=sys.stderr)
    print(file=sys.stderr)
    got = sha256_of(part)
    if got != sha256:
        part.unlink()
        raise SystemExit(f"sha256 mismatch for {url}: expected {sha256}, got {got}; run again to retry")
    part.rename(dest)


def features(data: Path, negatives: str) -> None:
    files = [VALIDATION] + ([ACAV] if negatives == "acav" else [])
    for name, sha in files:
        print(f"==> features: {name}", file=sys.stderr)
        fetch(f"{HF}/{FEATURES_REPO}/resolve/{FEATURES_REV}/{name}", data / name, sha)


def impulse_responses(data: Path) -> None:
    print("==> room impulse responses", file=sys.stderr)
    snapshot_download(RIR_REPO, repo_type="dataset", revision=RIR_REV,
                      allow_patterns="16khz/*.wav", local_dir=data / "mit_rirs")


def to_16k_mono(audio: np.ndarray, rate: int) -> np.ndarray:
    if audio.ndim == 2:
        audio = audio.mean(axis=1)
    if rate != RATE:
        g = gcd(rate, RATE)
        audio = resample_poly(audio, RATE // g, rate // g)
    return (np.clip(audio, -1, 1) * 32767).astype(np.int16)


def background(data: Path, shards: int) -> None:
    out = data / "audioset_16k"
    out.mkdir(exist_ok=True)
    for i in range(shards):
        stamp = out / f".shard-{i:02d}-done"
        if stamp.exists():
            continue
        print(f"==> background audio: AudioSet shard {i + 1} of {shards}", file=sys.stderr)
        # Into data/ rather than the Hugging Face cache, so that it can be
        # deleted once its clips are written.
        parquet = hf_hub_download(AUDIOSET_REPO, f"data/bal_train/{i:02d}.parquet",
                                  repo_type="dataset", revision=AUDIOSET_REV,
                                  local_dir=data / "download")
        table = pq.read_table(parquet, columns=["video_id", "audio"])
        for video_id, audio in zip(table.column("video_id").to_pylist(),
                                   table.column("audio").to_pylist()):
            try:
                samples, rate = soundfile.read(io.BytesIO(audio["bytes"]), dtype="float32")
            except (RuntimeError, soundfile.LibsndfileError) as e:
                print(f"  skipping {video_id}: {e}", file=sys.stderr)
                continue
            if len(samples) < rate:  # under 1 s: too short to mix under a phrase
                continue
            wavfile.write(out / f"{video_id}.wav", RATE, to_16k_mono(samples, rate))
        Path(parquet).unlink()  # the WAVs are what training reads
        stamp.touch()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--background-shards", type=int, required=True,
                        help=f"AudioSet shards to use, 1 to {AUDIOSET_SHARDS}; each holds about 1.4 hours")
    parser.add_argument("--negatives", choices=["acav", "validation"], required=True,
                        help="acav: the 2000 hours (17 GB); validation: only the 11 hours, for a quick test run")
    args = parser.parse_args()
    if not 1 <= args.background_shards <= AUDIOSET_SHARDS:
        raise SystemExit(f"--background-shards must be 1 to {AUDIOSET_SHARDS}")
    data = args.work / "data"
    data.mkdir(parents=True, exist_ok=True)
    impulse_responses(data)
    background(data, args.background_shards)
    features(data, args.negatives)


if __name__ == "__main__":
    main()
