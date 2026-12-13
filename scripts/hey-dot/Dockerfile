# Trains an openWakeWord model for "Hey Dot" (or another phrase) on an NVIDIA
# GPU. Runs on your computer, never on the satellite. See docs/pits-hey-dot.md.
#
# Everything is pinned, because openWakeWord's training script depends on old
# interfaces of the libraries around it:
#   - openWakeWord at 368c037 (2025-12-30): train.py.
#   - piper-sample-generator v2.0.0: the last version with generate_samples.py
#     at its root, which train.py imports. v3 moved it into a package.
#   - torch 2.8.0 built for CUDA 12.8, the CUDA line with kernels for RTX 50
#     series GPUs (Blackwell). torchaudio 2.9 removes set_audio_backend and
#     changes info and load, which torch-audiomentations 0.11 calls; 2.8 only
#     warns about them.
#   - Python 3.11: piper-phonemize 1.1.0 ships wheels up to 3.11.
#   - No TensorFlow: Pinna takes the .onnx model, so the .tflite conversion
#     (train.py --convert_to_tflite, TensorFlow 2.8) is left out, and
#     patch_train.py turns it off.
FROM python:3.11-slim-bookworm

ARG TORCH_INDEX=https://download.pytorch.org/whl/cu128
ARG OWW_COMMIT=368c03716d1e92591906a84949bc477f3a834455
ARG PSG_TAG=v2.0.0

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl git build-essential libsndfile1 \
    && rm -rf /var/lib/apt/lists/*

RUN pip install --no-cache-dir --index-url "$TORCH_INDEX" torch==2.8.0 torchaudio==2.8.0

COPY requirements.txt /opt/hey-dot/requirements.txt
RUN pip install --no-cache-dir -r /opt/hey-dot/requirements.txt

# openWakeWord without its own requirements: they pull TensorFlow Lite and a
# noise suppressor that training doesn't use. requirements.txt has the rest.
RUN git clone https://github.com/dscripka/openWakeWord /opt/openwakeword \
    && git -C /opt/openwakeword checkout --quiet "$OWW_COMMIT"
COPY patch_train.py /opt/hey-dot/patch_train.py
RUN python3 /opt/hey-dot/patch_train.py \
    && pip install --no-cache-dir --no-deps -e /opt/openwakeword

RUN git clone --depth 1 --branch "$PSG_TAG" https://github.com/rhasspy/piper-sample-generator /opt/piper-sample-generator

# The feature models train.py computes features with. They must be the ones
# Pinna runs (scripts/fetch-models.sh pins the same hashes), or the trained
# classifier sees other features on the satellite than in training.
COPY fetch.sh /opt/hey-dot/fetch.sh
RUN set -eu; \
    oww=https://github.com/dscripka/openWakeWord/releases/download/v0.5.1; \
    res=/opt/openwakeword/openwakeword/resources/models; \
    mkdir -p "$res"; \
    sh /opt/hey-dot/fetch.sh "$oww/melspectrogram.onnx" "$res/melspectrogram.onnx" ba2b0e0f8b7b875369a2c89cb13360ff53bac436f2895cced9f479fa65eb176f; \
    sh /opt/hey-dot/fetch.sh "$oww/embedding_model.onnx" "$res/embedding_model.onnx" 70d164290c1d095d1d4ee149bc5e00543250a7316b59f31d056cff7bd3075c1f; \
    sh /opt/hey-dot/fetch.sh \
      https://github.com/rhasspy/piper-sample-generator/releases/download/v2.0.0/en_US-libritts_r-medium.pt \
      /opt/piper-sample-generator/models/en_US-libritts_r-medium.pt \
      e95ee53770bf598c354a6e6dbfc95ccb259aeeb501d35a86be8a767429ab0ff6; \
    chmod -R a+rwX /opt/openwakeword/openwakeword/resources

COPY prepare_data.py write_config.py check_model.py train.sh /opt/hey-dot/

# The generator is a whole pickled module, which torch >= 2.6 refuses to load
# by default. It comes from the hash-pinned release above.
ENV TORCH_FORCE_NO_WEIGHTS_ONLY_LOAD=1 \
    HF_HOME=/work/cache/huggingface \
    PYTHONUNBUFFERED=1

WORKDIR /work
ENTRYPOINT ["bash", "/opt/hey-dot/train.sh"]
