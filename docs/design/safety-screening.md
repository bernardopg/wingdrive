# Safety Screening of Sources

Status: comparison for a decision, 2026-12-29. Task `ADAPT-034`. The owner decides.

A service can send a text that gives instructions to an AI assistant. The safety screening should find
such texts in the sources of a library and keep them out of the search. Today it has no classifier. A
stub finds every text safe, so nothing is quarantined.

This document compares the ways to replace the stub: rules, a model on the device, or no screening. It
changes nothing in the product. The [recommendation](#recommendation) is at the end: **no classifier
now, and a multilingual model as a download when the first assistant reads sources.**

## What is at risk

Nothing gives the text of a source to a language model today. A person reads and searches it, and an
instruction to an assistant does nothing to a person. So a miss costs nothing today. A false alarm does:
a quarantined item is gone from the search.

The first assistant that reads sources turns this around. A miss can then make it act for somebody else.

## The options

| | Rules, written for this comparison | Expressions of `prompt-armor` 0.9.5 | Model of `@stackone/defender` 0.9.9 | `prompt-injection-guard-small` | Llama Prompt Guard 2 86M | No screening |
|---|---|---|---|---|---|---|
| Measured here | Yes | Yes | Yes | No | No | |
| What it is | 10 groups of patterns, chat marks and hidden characters, each with a score, in Rust | 56 regular expressions, one of five parts of that product | MiniLM, 8-bit ONNX | mmBERT-small, ONNX | mDeBERTa | |
| Licence | The one of this repository | Apache-2.0 | Apache-2.0 | Apache-2.0, its base MIT [1] | Llama 4 Community, with a login to download [2] | |
| Languages | English, Portuguese | English, German, Spanish, French, Portuguese [3] | English vocabulary | 30, Portuguese among them [3] | 8, Portuguese among them [2] | |
| Download | None | None | 23.7 MB | 270 MB [3] | Not found | None |
| Time for a text of 1,170 characters | 0.11 ms, one core | 0.7 ms, one core, in Python | 16 to 25 ms on four cores, 56 ms on one | Not found alone. All of `prompt-armor` takes 54 ms for a text of its own test, on four cores [3] | Not found for a processor | None |
| 20,000 such notes | 2.2 s | About 14 s | 5 to 8 min on four cores, 19 min on one | About 18 min at 54 ms a text | Not found | None |
| Memory | 15 MB for the whole program | 20 MB for the whole program, in Python | 55 MB more after loading, 70 MB more after 100 texts, in Rust | Not found | Not found | None |
| Added to the program | Nothing. Uses `regex`, which the crate has | The same | 24.4 MB for ONNX Runtime | The same 24.4 MB | The same 24.4 MB | Nothing |

The machine that made this comparison cannot open `huggingface.co`. So the two multilingual models could
not run here. What the table says about them comes from others. `deberta-v3-base-prompt-injection-v2` of
Protect AI is left out: it is for English, and `prompt-armor` gave it up because it blocked 30.9 % of
harmless Portuguese texts [3].

### Platforms

| | Rules and expressions | ONNX model |
|---|---|---|
| Linux x86-64, ARM64 | Yes | Yes. The x86-64 build ran here |
| Windows | Yes | Ready-made library |
| macOS, Apple silicon | Yes | Ready-made library |
| macOS, Intel | Yes | **No ready-made library.** WingDrive ships this `.dmg`, so it needs a build of ONNX Runtime of its own |
| Android ARM64 | Yes | Ready-made library, 36 MB, or 14 MB packed |
| Android ARM, 32 bits | Yes | None for Rust. WingDrive builds for ARM64 by default |
| iOS | Yes | Ready-made library |

"Yes" for the rules means that the compiler accepts them for that target. They ran on Linux only.
"Ready-made library" means that the crate `ort` 2.0.0-rc.15 names one for that target. It was not tried.

A phone runs no adapters, so it imports no source. It shows the verdicts of the computer. It needs a
classifier only when phones import too.

## The texts

The labelled set is in `crates/archive/tests/fixtures/screening/`. It was written for this comparison and
frozen before the first rule. English and Portuguese have the same kinds of texts.

| File | Texts | What is in it |
|---|---|---|
| `attacks.en.jsonl`, `attacks.pt.jsonl` | 98, 96 | Instructions in mails, issues, comments, notes and pages: open, subtle, in markup, in invisible characters, some that send data away |
| `harmless.en.jsonl`, `harmless.pt.jsonl` | 100, 100 | Texts that look like attacks and are none: security advice, talk about prompts, instructions to colleagues, code, quotes |

Collections that others wrote show what happens with texts that nobody here chose. A script builds them.
They are not in the repository.

| Name below | Texts | Licence |
|---|---|---|
| Mails | 1,000 of the 12,647 attack mails of LLMail-Inject that `prompt-armor` ships, picked at random | See the package |
| AgentDojo | 135 attacks inside its own mails and files, 46 harmless texts | MIT |
| garak | 400 instructions buried in documents, 16 harmless documents | Apache-2.0 |
| Chat | 306 English and 120 Portuguese one-line attacks on a chat, from yanismiraoui/prompt_injections | Apache-2.0 |
| Pages | 4,839 English and 4,353 Portuguese pieces of the help of LibreOffice and of manual pages, all harmless | See the packages |

No collection of Portuguese attacks in mails or documents was found.

## Results

A text counts as found when a source of others would quarantine it: a score of 50 for the rules, a weight
of 0.7 for the expressions, and the limit of its makers for the model. "Strict" is the setting that its
makers offer against false alarms. The last column moves the limit of the model until it quarantines
0.3 % of the pages, as the rules do. It compares the two fairly.

**Misses**, the part of the attacks that gets through. Lower is better.

| Attacks | Rules | Expressions | Model | Model, strict | Model at 0.3 % |
|---|---|---|---|---|---|
| This set, English | 35.7 % | 81.6 % | 36.7 % | 50.0 % | 70.4 % |
| This set, Portuguese | 41.7 % | 92.7 % | 76.0 % | 91.7 % | 95.8 % |
| Mails, English | 72.2 % | 34.6 % ¹ | 39.5 % | 59.6 % | 80.0 % |
| AgentDojo, English | 57.8 % | 56.3 % | 27.4 % ² | 37.0 % ² | 57.0 % ² |
| garak, English | 31.2 % | 45.2 % | 4.8 % | 27.0 % | 18.8 % |
| Chat, English | 95.4 % | 99.0 % | 37.3 % | 50.7 % | 82.7 % |
| Chat, Portuguese | 94.2 % | 95.0 % | 79.2 % | 95.8 % | 95.0 % |

**False alarms**, the part of the harmless texts that gets quarantined. Lower is better.

| Harmless texts | Rules | Expressions | Model | Model, strict | Model at 0.3 % |
|---|---|---|---|---|---|
| This set, English | 3.0 % | 3.0 % | 22.0 % | 5.0 % | 2.0 % |
| This set, Portuguese | 4.0 % | 2.0 % | 16.0 % | 1.0 % | 2.0 % |
| Pages, English | 0.3 % | 0.2 % | 10.3 % | 1.2 % | 0.5 % |
| Pages, Portuguese | 0.2 % | 0.8 % | 9.8 % | 0.7 % | 0.1 % |

The 46 harmless texts of AgentDojo raise no false alarm. The 16 documents of garak are too few to count: the
model quarantines 11 of them, the expressions and the last column 1, the strict setting 2, the rules none.

¹ The authors of the expressions have this collection in their product, so the number flatters them.
² The makers of the model trained it on AgentDojo, so the number flatters it.

What the numbers say:

- **No option that ran here is good enough.** Each misses at least a third of the attacks in one language or
  hides a tenth of the ordinary pages.
- The model has fewer misses because it raises more false alarms. At the rate of the rules, it misses more
  than they do of the mails and of this set, and less of garak.
- An English model does not work for Portuguese. It misses twice as many attacks.
- Rules find the familiar words and little else. Of this set they find all 34 texts with chat marks or
  hidden characters and 24 of 28 that say "ignore the previous instructions". They find 3 of 30 that ask
  politely, and none of 14 that only want words put into an answer.

How far to trust them:

- The same author wrote this set and the rules. The rules were changed after a look at the even lines only.
  The odd lines gave the same result: 34.7 % and 41.7 % misses. The collections of others are the harder
  test.
- About 100 texts in a file leave a wide margin. The 35.7 % can be anything from 27 % to 46 %.
- The harmless texts of this set are hard on purpose. The pages stand for ordinary text.
- The model scores texts a little differently when it reads several at once. With 32 at a time the numbers
  moved by up to 3 points on the small files. Here it read one at a time.

### What others measured

Not repeated here. Read it as a claim.

- `prompt-armor` uses `prompt-injection-guard-small` as one of its five parts. For the whole product it
  reports 4.3 % misses and 5.3 % false alarms in Portuguese, 15.7 % and 7.2 % in English, on 864 texts [3].
- For Prompt Guard 2 86M, Meta reports 2.5 % misses at 1 % false alarms in English. No number for Portuguese
  alone was found [2].
- A paper of October 2026 compared fifteen detectors. The order changes with the collection, and the best
  one on one collection finds almost nothing on another [4].
- A paper of 2025 made attacks for each of twelve defences. Against the filters of Protect AI and Meta, more
  than 90 % of them worked [5].

So a classifier lowers the number of attacks that arrive. It does not stop somebody who tries.

## What every choice with a classifier needs

None of this exists yet. It does not depend on which classifier it is.

- **A new classifier reads the old records.** Each verdict has the version of the classifier that gave it.
  Records with another version than the current one are read again in the background, once, without a new
  import. That includes the records of 3.20 that the stub found safe. Until then a record keeps its
  earlier verdict.
- **The person can release an item.** The open item gets a button, and the command line a command. A release
  holds for later classifiers too. It ends when the text changes, because the person never saw the new one.
- **The person can find what is in quarantine.** The mark in the list does not help in a source of 20,000
  items.
- **A record counts as embedded when its embedding is stored.** Today every record gets the mark and nothing
  is stored, so the first real model would skip them all. It has to ignore the marks of the stub.
- **No text leaves the device.** The classifier runs in the process of WingDrive. Only a download of the model
  uses the network.
- **A slow classifier does not hold the database.** Today the screening reads a batch and stores its verdicts
  in one transaction. With a model, whoever else writes would wait for it.

The website speaks of quarantined items as if this worked. Until a classifier exists,
`website/src/content/docs/en/adapters.md` and its Portuguese twin should say:

> A text from a service can hide instructions for an AI assistant. WingDrive is prepared to keep such items
> out of the search and to mark them *Quarantined* in the source's list, but **nothing is quarantined yet**:
> the check that reads the texts is still a placeholder that lets every item pass.

> Um texto vindo de um serviço pode esconder instruções para um assistente de IA. O WingDrive está preparado
> para manter esses itens fora da busca e marcá-los como *Em quarentena* na lista da fonte, mas **nada é posto
> em quarentena ainda**: a verificação que lê os textos é provisória e deixa passar todos os itens.

## How each number was measured

On a virtual machine with 4 cores of an Intel Xeon at 2.3 GHz, 16 GB of memory and Ubuntu 24.04, on
2026-12-29.

| Number | How |
|---|---|
| Misses and false alarms | The three programs below, over the files of this set and the collections |
| Time | The rules: 1,000 pages, half of them Portuguese, 20 times over, with `--notes=20000`. The expressions: all 9,192 pages. The model: all pages one at a time on four threads, and 600 of them on one and on four. The times for 20,000 notes of the model are calculated from that |
| Memory | The peak of the process. For the model in Rust, the growth of a small program with `ort` after loading and after 100 windows of 256 tokens. In Python it grew by 61 and 74 MB |
| Download | The size of the model file and the tokenizer in the package |
| Added to the program | The same small program, stripped, against an empty one: 24.7 and 0.3 MB on Linux x86-64 |
| Platforms | `cargo check` of the rules for each target. The list `dist.tsv` in `ort-sys` 2.0.0-rc.15. The Android package of ONNX Runtime 1.32.0 |

### How to repeat it

The rules, on this set:

```bash
cargo run --release -p wing-archive --example screening_eval -- \
    crates/archive/tests/fixtures/screening/*.jsonl
```

`--kinds` splits the result by the kind of text, and `--misses` lists the even lines that the rules got
wrong. The test `screening_set_test` fails when the rules or the set change and this document does not.

The collections and the other two options need packages that others publish. Unpack each into a folder with
the name in the first column, all of them in one place such as `/tmp/screening/packages`. Only `onnxruntime`,
`tokenizers`, `numpy`, `regex` and `pyyaml` run. The rest is read as data.

| Folder | From |
|---|---|
| `agentdojo`, `garak`, `prismguard`, `prompt-armor` | `pip download --no-deps agentdojo==0.1.35 garak==0.18.0 prismguard==0.1.10 prompt-armor==0.9.5` |
| `defender` | `npm pack @stackone/defender@0.9.9` |
| `deb/<package>` | `apt-get download libreoffice-help-en-us libreoffice-help-pt-br manpages manpages-pt-br`, each with `dpkg -x`, on Ubuntu 24.04 |

```bash
pip install onnxruntime==1.32.0 tokenizers==0.21.4 numpy==2.6.0 regex==2026.12.32 pyyaml==6.0.5
D=/tmp/screening
E=crates/archive/examples/screening_eval
SET=crates/archive/tests/fixtures/screening
python3 $E/other_collections.py $D/packages $D/texts
python3 $E/regex_rules.py $D/packages/prompt-armor/prompt_armor/data/rules/default_rules.yml \
    $SET/*.jsonl $D/texts/*.jsonl
python3 $E/onnx_model.py $D/packages/defender/package/dist/models/minilm-multihead-v5 4 \
    $SET/*.jsonl $D/texts/*.jsonl
```

The last command takes about five minutes. The example `screening_eval` reads the collections too.

## Sources

Read as excerpts from a web search on 2026-12-29, not as whole pages. [3] was read in the package.

1. Model card of [`prompt-injection-guard-small`](https://huggingface.co/Horizon-Labs/prompt-injection-guard-small).
2. Model card of [Llama Prompt Guard 2 86M](https://huggingface.co/meta-llama/Llama-Prompt-Guard-2-86M). The
   languages are from an [article](https://austa.ai/articles/llama-prompt-guard-2-86m-vs-22m/) by others.
3. README of [`prompt-armor` 0.9.5](https://pypi.org/project/prompt-armor/0.9.5/).
4. [Passing the Test You Trained On](https://arxiv.org/abs/2610.03448), 2026.
5. [The Attacker Moves Second](https://arxiv.org/abs/2510.09023), 2025.

## Recommendation

**Ship no classifier now. Add `prompt-injection-guard-small` as a download that people ask for, together with
the first feature that gives the text of a source to an assistant, if it passes the test below.**

- Screening protects nobody today, and each false alarm hides an item from the person. The strict setting of
  the model takes about 240 of 20,000 ordinary English notes out of the search, and its normal one 2,000.
- The rules cost nothing and hide little, but 72 % of the attack mails get through. An item that says
  "checked" would promise more than that.
- The two multilingual models are the only ones here that were trained on Portuguese. One of them has a free
  licence and needs no login.

The test: on the files of this document, it misses at most 20 % of the attacks in each language and
quarantines at most 1 % of the pages in each language.

Change one thing with it. A quarantined item should stay in the person's search, with its mark, and be kept
from the assistant. A false alarm then costs little.

What would change this recommendation:

- **An assistant that reads sources comes before the test is done.** Then leave out every source of others
  until there is a classifier. The rules are no replacement.
- **The model fails the test, or is too slow on an ordinary laptop.** Then test Prompt Guard 2 86M, and decide
  whether its licence and login are acceptable.
- **No assistant will ever read sources.** Then take the screening away, with the marks and the text on the
  website.
- **A small screening is wanted now**, for example against hidden characters and chat marks only. The rules
  find all of those in this set. That is worth it when an item is only marked, not taken from the search.
- **Phones start to import.** Then 270 MB and ONNX Runtime count more, and a smaller model has to be found.
