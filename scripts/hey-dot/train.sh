#!/usr/bin/env bash
# Train an openWakeWord model inside the container (Dockerfile): download the
# data, write the configuration, generate and augment the clips, train, check.
# Every step skips what an earlier run finished, so run it again after an
# interruption. Settings come from the environment; docs/pits-hey-dot.md
# explains each one.
set -euo pipefail

PHRASE=${PHRASE:-hey dot}
MODEL_NAME=${MODEL_NAME:-hey_dot}
SAMPLES=${SAMPLES:-50000}
SAMPLES_VAL=${SAMPLES_VAL:-5000}
STEPS=${STEPS:-50000}
TTS_BATCH=${TTS_BATCH:-100}
BACKGROUND_SHARDS=${BACKGROUND_SHARDS:-4}
NEGATIVES=${NEGATIVES:-acav}
REQUIRE_GPU=${REQUIRE_GPU:-1}
# Phrases close to "hey dot" that should not wake the satellite, on top of the
# ones train.py derives from the phrase's sounds. Separated by commas.
NEGATIVE_PHRASES=${NEGATIVE_PHRASES-hey dad,hey doc,hey dog,hey don,hot dog,hey,dot}

work=/work
tools=/opt/hey-dot
train=/opt/openwakeword/openwakeword/train.py
config=$work/$MODEL_NAME.yml

python3 - "$REQUIRE_GPU" <<'EOF'
import sys, torch
if torch.cuda.is_available():
    print(f"==> GPU: {torch.cuda.get_device_name(0)}, torch {torch.__version__}, CUDA {torch.version.cuda}")
elif sys.argv[1] == "1":
    sys.exit("No CUDA GPU is visible in the container. Start it with --gpus all and check "
             "the NVIDIA Container Toolkit (docs/pits-hey-dot.md). REQUIRE_GPU=0 runs on the "
             "CPU, which takes days at the default sizes.")
else:
    print("==> no GPU: running on the CPU (REQUIRE_GPU=0)")
EOF

python3 "$tools/prepare_data.py" --work "$work" \
  --background-shards "$BACKGROUND_SHARDS" --negatives "$NEGATIVES"

negative_args=()
IFS=, read -ra negative_list <<<"$NEGATIVE_PHRASES"
for phrase in "${negative_list[@]}"; do
  [[ -n $phrase ]] && negative_args+=(--negative-phrase "$phrase")
done
python3 "$tools/write_config.py" --work "$work" --phrase "$PHRASE" --model-name "$MODEL_NAME" \
  --samples "$SAMPLES" --samples-val "$SAMPLES_VAL" --steps "$STEPS" --tts-batch "$TTS_BATCH" \
  --negatives "$NEGATIVES" "${negative_args[@]}" >"$config"
echo "==> configuration: $config"

echo "==> 1/3 generating synthetic clips"
python3 "$train" --training_config "$config" --generate_clips
echo "==> 2/3 augmenting the clips and computing features"
python3 "$train" --training_config "$config" --augment_clips
echo "==> 3/3 training"
python3 "$train" --training_config "$config" --train_model

model=$work/out/$MODEL_NAME.onnx
echo "==> checking $model"
python3 "$tools/check_model.py" "$model" \
  --positive-features "$work/out/$MODEL_NAME/positive_features_test.npy"
echo "==> done: $model"
