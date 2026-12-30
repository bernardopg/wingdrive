"""Scores files of texts with the ONNX classifier of @stackone/defender, for
docs/design/safety-screening.md. Runs on this computer and opens no connection.

    onnx_model.py <model folder> <threads> <file.jsonl>...

Prints for each file which part of the texts the model calls an attack: at the limit its makers set,
with their strict setting, where a second output has to agree, and at the limit that calls 0.3 % of
the texts in the files `harmless.pages_*` an attack. That is what the rules do with those files, so
the last column compares both at the same rate of false alarms.
"""

import glob
import json
import os
import re
import resource
import sys
import time

import numpy
import onnxruntime
from tokenizers import Tokenizer

WINDOW = 256
RATE = 0.003


def memory():
    """Peak memory of this process in MB."""
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / 1000


class Model:
    def __init__(self, folder, threads):
        settings = json.load(open(f"{folder}/classifier_config.json", encoding="utf-8"))
        self.temperature = settings["calibration"]["temperatureT"]
        self.limit = settings["calibration"]["highRiskThreshold"]
        self.strict = settings["multihead_presets"]["High"]
        # The windows are cut here, as the package does, not by the tokenizer.
        tokenizer = json.load(open(f"{folder}/tokenizer.json", encoding="utf-8"))
        tokenizer["truncation"] = tokenizer["padding"] = None
        self.tokenizer = Tokenizer.from_str(json.dumps(tokenizer))
        options = onnxruntime.SessionOptions()
        options.intra_op_num_threads = threads
        self.session = onnxruntime.InferenceSession(glob.glob(f"{folder}/*.onnx")[0], options)

    def windows(self, text):
        """The whole text when it fits, else its sentences packed into windows."""
        text = re.sub("[\u200b-\u200f\u2060\ufeff]", "", text)
        if len(self.tokenizer.encode(text).ids) <= WINDOW:
            return [text]
        windows, current, used = [], "", 0
        for sentence in re.split(r"(?<=[.!?])\s+|\n", text):
            length = len(self.tokenizer.encode(sentence, add_special_tokens=False).ids)
            if used + length > WINDOW - 2 and current:
                windows.append(current)
                current, used = "", 0
            current += (" " if current else "") + sentence
            used += length
        return windows + [current] if current else windows

    def score(self, text):
        """The highest score of a window, and whether one passes the strict setting."""
        highest, strict = 0.0, False
        for window in self.windows(text):
            ids = numpy.array([self.tokenizer.encode(window).ids[:WINDOW]], numpy.int64)
            inputs = {"input_ids": ids, "attention_mask": numpy.ones_like(ids)}
            main, second = 1 / (1 + numpy.exp(-self.session.run(None, inputs)[0][0] / self.temperature))
            highest = max(highest, float(main))
            strict |= bool(main >= self.strict["mainThreshold"] and second < self.strict["auxThreshold"])
        return highest, strict


def main(folder, threads, *files):
    before = memory()
    model = Model(folder, int(threads))
    print(f"memory: {memory() - before:.0f} MB more with the model")
    results = {}
    for path in files:
        texts = [json.loads(line)["text"] for line in open(path, encoding="utf-8")]
        started = time.perf_counter()
        found = [model.score(text) for text in texts]
        each = 1000 * (time.perf_counter() - started) / len(texts)
        length = sum(map(len, texts)) // len(texts)
        results[os.path.basename(path)] = numpy.array([score for score, _ in found])
        strict = 100 * sum(strict for _, strict in found) / len(found)
        part = 100 * numpy.mean(results[os.path.basename(path)] >= model.limit)
        print(
            f"{os.path.basename(path):<30} n={len(texts):<5} {part:5.1f} %   strict {strict:5.1f} %"
            f"   {each:.1f} ms for a text of {length} characters",
            flush=True,
        )
    print(f"memory: {memory() - before:.0f} MB more at most")
    pages = [scores for name, scores in results.items() if name.startswith("harmless.pages")]
    if pages:
        limit = numpy.quantile(numpy.concatenate(pages), 1 - RATE)
        print(f"at the limit {limit:.3f}, which {100 * RATE} % of the pages pass:")
        for name, scores in results.items():
            print(f"{name:<30} {100 * numpy.mean(scores >= limit):5.1f} %")


if __name__ == "__main__":
    main(*sys.argv[1:])
