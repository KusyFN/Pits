"""Check that a trained model is one the satellite will take.

Runs inside the training container. The satellite runs the same checks when you
add the model, and more (ADR 0013): one input of shape [1, 16, 96] (16 frames of
openWakeWord v0.5.1 embeddings), one score from 0 to 1, at most 2 MiB. Then it
prints the scores for the positive test clips, so that you see the model wakes
on its phrase before you copy it anywhere.
"""

import argparse
from pathlib import Path

import numpy as np
import onnxruntime as ort

MAX_BYTES = 2 * 1024 * 1024


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("model", type=Path)
    p.add_argument("--positive-features", type=Path,
                   help="positive_features_test.npy from the training output")
    args = p.parse_args()

    size = args.model.stat().st_size
    if size > MAX_BYTES:
        raise SystemExit(f"{args.model} is {size} bytes; the satellite takes at most {MAX_BYTES}")
    session = ort.InferenceSession(str(args.model), providers=["CPUExecutionProvider"])
    inputs = session.get_inputs()
    if len(inputs) != 1 or list(inputs[0].shape) != [1, 16, 96]:
        raise SystemExit(f"want one input of shape [1, 16, 96], got {[(i.name, i.shape) for i in inputs]}")
    silence = session.run(None, {inputs[0].name: np.zeros((1, 16, 96), np.float32)})[0]
    print(f"{args.model.name}: {size} bytes, input {inputs[0].shape}, score on zero features {float(silence.ravel()[0]):.4f}")

    if args.positive_features:
        clips = np.load(args.positive_features, mmap_mode="r")
        scores = []
        for clip in clips:
            # the highest score over the clip, as the satellite would see it
            windows = [clip[i:i + 16] for i in range(clip.shape[0] - 15)]
            best = max(float(session.run(None, {inputs[0].name: w[None].astype(np.float32)})[0].ravel()[0])
                       for w in windows)
            scores.append(best)
        scores = np.array(scores)
        print(f"positive test clips: {len(scores)}, woke at 0.5 on {np.mean(scores >= 0.5):.1%}, median score {np.median(scores):.3f}")


if __name__ == "__main__":
    main()
