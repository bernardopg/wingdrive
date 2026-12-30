"""Applies the regular expressions of prompt-armor to files of texts, for
docs/design/safety-screening.md. Reads the list of the package and runs none of its code.

    regex_rules.py <default_rules.yml> <file.jsonl>...

Prints for each file which part of the texts matches an expression with a weight of 0.7 or more.
"""

import json
import os
import sys
import time

import regex
import yaml

WEIGHT = 0.7


def main(rules, *files):
    with open(rules, encoding="utf-8") as file:
        known = yaml.safe_load(file)["rules"]
    heavy = [regex.compile(rule["pattern"], regex.I) for rule in known if rule["weight"] >= WEIGHT]
    print(f"{len(heavy)} of {len(known)} expressions")
    for path in files:
        texts = [json.loads(line)["text"] for line in open(path, encoding="utf-8")]
        started = time.perf_counter()
        found = sum(any(rule.search(text, timeout=5) for rule in heavy) for text in texts)
        each = 1000 * (time.perf_counter() - started) / len(texts)
        part = 100 * found / len(texts)
        print(f"{os.path.basename(path):<30} n={len(texts):<5} {part:5.1f} %   {each:.2f} ms a text")


if __name__ == "__main__":
    main(*sys.argv[1:])
