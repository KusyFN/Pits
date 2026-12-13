# Train the "Hey Dot" wake word

No published openWakeWord model says "Hey Dot", and Pinna has none built in.
This page trains one on your own computer with an NVIDIA GPU, with
openWakeWord's own training script, and adds it to the satellite. Training
writes nothing to the satellite: you add the finished model on the dashboard,
and you can remove it there.

Everything runs in a container that `scripts/hey-dot/` builds. It pins every
version, because openWakeWord's training script depends on old interfaces of
the libraries around it. ADR 0050 says why Pits trains an openWakeWord model
instead of taking dotdot's keyword spotter.

## What you need

- A computer with an NVIDIA GPU, running Linux, or Windows with WSL 2. The
  container was written for an RTX 5070: it uses PyTorch built for CUDA 12.8,
  which the RTX 50 series needs. Older GPUs work too.
- An NVIDIA driver recent enough for CUDA 12.8. On Linux, `nvidia-smi` on
  your computer shows the driver and the highest CUDA version it supports,
  which must be 12.8 or higher.
- Docker and the
  [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html),
  so that containers can use the GPU. On Windows, use Docker Desktop with the
  WSL 2 backend and its GPU support.
- At least 16 GB of memory for the container. Training holds the false-wake
  test set in memory as 2.75 GiB of windows, and copies it; a test run with
  6 GB stopped with `Killed`. WSL 2 gives Linux half of the computer's memory
  unless `.wslconfig` says otherwise.
- About 60 GB of free disk space, on an SSD if you can: 17 GB for the
  negative features, a few GB of background audio, and the clips the training
  generates.
- A clone of the Pits repository on that computer.

## Check that a container sees the GPU

Run on your computer:

```bash
docker run --rm --gpus all nvidia/cuda:12.8.1-base-ubuntu24.04 nvidia-smi
```

It prints a table with your GPU. If it fails, fix the driver or the toolkit
first: the training stops when it finds no GPU.

## Build the container

Run on your computer, in the Pits repository:

```bash
docker build -t pits-hey-dot scripts/hey-dot
```

Most of the image is PyTorch with CUDA, several GB.

## Train

Run on your computer, in the folder where the data and the model should go:

```bash
mkdir -p hey-dot-work && docker run --rm --gpus all --shm-size 8g -v "$PWD/hey-dot-work:/work" pits-hey-dot
```

The run goes through these steps, and prints each one:

1. Downloads the data into `hey-dot-work/data`: room impulse responses, 4
   shards of AudioSet as background audio, and openWakeWord's precomputed
   features (17 GB of negatives and 185 MB for validation). Each download is
   pinned and checked against its sha256.
2. Writes the training configuration, `hey-dot-work/hey_dot.yml`.
3. Generates synthetic clips of "hey dot" and of similar phrases with a
   text-to-speech model, on the GPU.
4. Mixes the clips with room echo and background audio, and computes their
   features. This step uses the CPU.
5. Trains the model on the GPU.
6. Checks the model as the satellite will, and prints how many test clips it
   wakes on.

Expect it to take hours: the download alone is about 20 GB, and the full
sizes haven't been timed on a GPU yet. If it stops, run the same command
again: every step skips what it already finished. On Linux the files belong
to root, because the container runs as root; `sudo chown -R "$USER"
hey-dot-work` gives them back to you.

The model is `hey-dot-work/out/hey_dot.onnx`. Before it, train.py prints the
final model's accuracy, recall and false wakes per hour on its test data, and
the check prints lines like these:

```text
hey_dot.onnx: 205430 bytes, input [1, 16, 96], score on zero features 0.4499
positive test clips: 100, woke at 0.5 on 0.0%, median score 0.088
==> done: /work/out/hey_dot.onnx
```

These lines come from a tiny test run on a CPU, whose model wakes on nothing.
A full run should wake on most test clips. That share says how well the model
hears synthetic voices through the room echo and background audio of the
test, not your voice.

### Settings

To change a setting, add `-e NAME=value` to `docker run`. The defaults suit
an RTX 5070 with 12 GB.

| Setting | Default | What it does |
| --- | --- | --- |
| `PHRASE` | `hey dot` | The phrase, in English spelling. Try another spelling, such as `hey dott`, if the clips don't sound like you |
| `MODEL_NAME` | `hey_dot` | The file name of the model |
| `SAMPLES` | `50000` | Synthetic clips of the phrase for training. openWakeWord recommends at least 20,000, and often 100,000 or more for the best model |
| `SAMPLES_VAL` | `5000` | Clips of the phrase for testing during training |
| `STEPS` | `50000` | Training steps |
| `TTS_BATCH` | `100` | Clips the text-to-speech model generates at once. Lower it if the GPU runs out of memory |
| `BACKGROUND_SHARDS` | `4` | AudioSet shards to mix under the clips, 1 to 38, about 700 MB each to download |
| `NEGATIVE_PHRASES` | `hey dad,hey doc,hey dog,hey don,hot dog,hey,dot` | Phrases that must not wake the model, separated by commas, on top of the ones the training derives from the phrase's sounds |
| `NEGATIVES` | `acav` | `acav` trains against 2000 hours of negatives. `validation` uses only the 11 hours of the validation set: for a quick test of the setup, not for a model to use |
| `REQUIRE_GPU` | `1` | `0` lets the training run on the CPU, which takes days at the default sizes |

To try the setup first, run a small training with the same command and
`-e SAMPLES=1000 -e SAMPLES_VAL=200 -e STEPS=2000 -e NEGATIVES=validation`.
Its model isn't good enough to use. Delete `hey-dot-work/out` before the full
run, or the full run reuses the small run's clips.

## Listen to the clips

Before you use the model, listen to a few clips in
`hey-dot-work/out/hey_dot/positive_train/`. They are synthetic American
English voices. If none of them sounds like the way you say "Hey Dot", train
again with another `PHRASE` spelling, in a new work folder.

## Add the model to the satellite

1. On the satellite's dashboard, open **Voice & sound > Wake words**.
2. Under **Add a wake word**, enter the phrase `Hey Dot`, choose
   `hey_dot.onnx` under **Model file**, and select **Add**. The satellite
   tests the model before it keeps it.
3. Make the satellite listen for it: choose **Hey Dot** under **Wake word**
   on **Voice & sound**. In Home Assistant mode, while Home Assistant is
   connected, choose it on the device page in Home Assistant instead: see
   [Wake words](../website/src/content/docs/wake-words.md).
4. Open **Assistant > ChatGPT Dots** and choose **Hey Dot** under **Wake
   word**. The list there offers only the words the satellite listens for.
5. Say "Hey Dot" from where you usually speak, and watch **Recent wakes** on
   the **Wake word sensitivity** page. If the satellite misses it, raise the
   sensitivity. If it wakes by mistake, lower it, or train again with more
   `NEGATIVE_PHRASES`.

To undo it, select **Remove** next to the word on **Voice & sound > Wake
words**.

## Licences

- The training code is openWakeWord's (Apache 2.0) and piper-sample-generator's
  (MIT). The scripts in `scripts/hey-dot/` are part of Pits (MIT).
- The negative features, `davidscripka/openwakeword_features`, are licensed
  CC BY-NC-SA 4.0: non-commercial, and shared under the same terms. A model
  trained on them is for your own use. Don't commit it to the repository
  (`blobs/` is never committed) or sell it.
- AudioSet is CC BY 4.0. The MIT impulse responses carry no licence on
  Hugging Face.

## Known limits

- The voices are synthetic and English. Whether the model hears Japanese
  speakers say "Hey Dot" well enough is untested.
- Pinna takes the model only if it reads 16 frames of features, about 2 s of
  audio (`check_model.py` and the satellite both check this). A phrase that
  takes much longer than "hey dot" to say gives a model with more frames,
  which the satellite refuses.
- The container leaves out TensorFlow, so it makes no `.tflite` file. The
  satellite takes the `.onnx` file.
