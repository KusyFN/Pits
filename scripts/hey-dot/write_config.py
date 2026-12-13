"""Write the training configuration for train.py from openWakeWord's example.

Runs inside the training container. Starts from examples/custom_model.yml at
the pinned commit, whose comments document every value, and changes only what
the phrase, the sizes and the data paths need.
"""

import argparse
import sys
from pathlib import Path

import yaml

EXAMPLE = Path("/opt/openwakeword/examples/custom_model.yml")


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--work", type=Path, required=True)
    p.add_argument("--phrase", required=True)
    p.add_argument("--model-name", required=True)
    p.add_argument("--negative-phrase", action="append", default=[],
                   help="a phrase the model must not wake on; repeat for more")
    p.add_argument("--samples", type=int, required=True)
    p.add_argument("--samples-val", type=int, required=True)
    p.add_argument("--steps", type=int, required=True)
    p.add_argument("--tts-batch", type=int, required=True)
    p.add_argument("--negatives", choices=["acav", "validation"], required=True)
    args = p.parse_args()

    data = args.work / "data"
    config = yaml.safe_load(EXAMPLE.read_text())
    config.update({
        "model_name": args.model_name,
        "target_phrase": [args.phrase],
        "custom_negative_phrases": args.negative_phrase,
        "n_samples": args.samples,
        "n_samples_val": args.samples_val,
        "steps": args.steps,
        "tts_batch_size": args.tts_batch,
        "piper_sample_generator_path": "/opt/piper-sample-generator",
        "output_dir": str(args.work / "out"),
        "rir_paths": [str(data / "mit_rirs" / "16khz")],
        "background_paths": [str(data / "audioset_16k")],
        "background_paths_duplication_rate": [1],
        "false_positive_validation_data_path": str(data / "validation_set_features.npy"),
    })
    negatives = ("openwakeword_features_ACAV100M_2000_hrs_16bit.npy"
                 if args.negatives == "acav" else "validation_set_features.npy")
    config["feature_data_files"] = {"negatives": str(data / negatives)}
    config["batch_n_per_class"] = {"negatives": 1024, "adversarial_negative": 50, "positive": 50}
    yaml.safe_dump(config, sys.stdout, sort_keys=False, allow_unicode=True)


if __name__ == "__main__":
    main()
