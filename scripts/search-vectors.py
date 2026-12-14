"""Export static word vectors from a local all-MiniLM-L6-v2 ONNX snapshot."""

import argparse
import os
from pathlib import Path

import numpy as np
import onnxruntime as ort
from tokenizers import Tokenizer


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("snapshot", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    tokenizer = Tokenizer.from_file(str(args.snapshot / "tokenizer.json"))
    options = ort.SessionOptions()
    options.intra_op_num_threads = min(4, os.cpu_count() or 1)
    session = ort.InferenceSession(
        str(args.snapshot / "model.onnx"), options, providers=["CPUExecutionProvider"]
    )
    vocab = tokenizer.get_vocab()
    words = sorted(w for w in vocab if w.isalpha() and len(w) > 1)
    vectors = []
    for start in range(0, len(words), 128):
        batch = words[start : start + 128]
        ids = np.array([[vocab["[CLS]"], vocab[w], vocab["[SEP]"]] for w in batch], dtype=np.int64)
        inputs = {
            "input_ids": ids,
            "attention_mask": np.ones_like(ids),
            "token_type_ids": np.zeros_like(ids),
        }
        hidden = session.run(["last_hidden_state"], inputs)[0]
        vectors.append(hidden.mean(axis=1))
    matrix = np.concatenate(vectors)
    # Remove the shared component from the identical special tokens.
    matrix -= matrix.mean(axis=0)
    matrix /= np.maximum(np.linalg.norm(matrix, axis=1, keepdims=True), 1e-8)
    with args.output.open("x", encoding="utf-8", newline="\n") as out:
        out.write(f"{len(words)} {matrix.shape[1]}\n")
        for word, vector in zip(words, matrix, strict=True):
            out.write(word + " " + " ".join(f"{x:.6f}" for x in vector) + "\n")


if __name__ == "__main__":
    main()
