import json, sys

with open(json.load(sys.stdin)["config"]["file"], encoding="utf-8") as lines:
    for line in lines:
        print(line.strip())
