"""Turn off the .tflite conversion that openWakeWord's train.py always runs.

train.py declares --convert_to_tflite with default="False", a string, which is
true, so it converts on every run and fails without TensorFlow, after it saved
the .onnx model. The container has no TensorFlow (Pinna takes the .onnx), so
the default becomes False. Fails if train.py no longer has that text.
"""

from pathlib import Path

TRAIN = Path("/opt/openwakeword/openwakeword/train.py")
OLD = ('"--convert_to_tflite",\n'
       '        help="Convert the trained ONNX model to TFLite format",\n'
       '        action="store_true",\n'
       '        default="False",')

text = TRAIN.read_text()
if text.count(OLD) != 1:
    raise SystemExit(f"{TRAIN} changed: check the --convert_to_tflite patch")
TRAIN.write_text(text.replace(OLD, OLD.replace('default="False"', "default=False")))
