---
id: ADAPT-012
title: "GitHub adapter: repositories, issues, pull requests and stars"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: High
milestone: M5
sprint: S07
tags: [adapters, github, api]
depends_on: [ADAPT-004, ADAPT-008]
last_updated: 2026-12-05
---

## Description

Index the user's repositories, starred repositories, and the issues and pull requests they authored,
were assigned or review, with comments. Authenticate with a personal access token stored in the
secret store, or reuse the `gh` CLI token when present. Starts from `adapters/github`. Real data:
account `bernardopg`.

## Implementation Steps

- [x] Token from the secret store or `gh auth token`; never written to logs or the source database (secret config field; detect reads only the CLI user)
- [x] Paginated REST or GraphQL calls with rate-limit handling and `since` cursors
- [x] Repositories, stars, issues, pull requests and comments as related records
      (1.1.0, bernardopg/wingdrive-adapters#14, index 16: each issue and pull request comment is a
      `comment` record with `belongs_to = ["item"]`, and the item's `comments` field holds their
      text for search. A changed issue has its comments listed again, so edited and deleted ones
      are noticed (ids per issue in `data_dir/comments.json`); issues left by the rate limit or the
      10 minute budget wait in the cursor. Harness case `issue-comments` replays recorded API
      answers; 4 new unit tests cover writes, edits, deletions, the switch, the rate limit and the
      budget.)
- [x] Review comments on lines of a pull request's diff (`/repos/{repo}/pulls/{n}/comments`), which the issue comments endpoint leaves out
(1.2.0, bernardopg/wingdrive-adapters#17: each is a `comment` record `review_comment:<id>` with
`path` and `line`, and the pull request's `comments` shows it as `author on path:line: text`.
Every changed pull request is listed, since GitHub's comment count leaves review comments out.)
- [x] Real sync of comments on account `bernardopg` with the `gh` token after 1.1.0: counts, requests used, second run
(2026-12-04, isolated debug daemon with ADAPT-027, adapter from `WINGDRIVE_DEV_ADAPTERS`. A source
created with 1.0.4: 4,196 items in 129 s, 44 requests. Reloaded as 1.2.0 (`wing sources
reload-adapter github`: "1.0.4 -> 1.2.0", schema changed). First 1.2.0 sync: every issue listed
again for the comments, 813 s, 1,596 requests, 1,157 comments (210 review comments) on 589 items,
2,893 issues left in `comments_pending`. Second sync: 618 s, 1,472 requests, `issues_since`
unchanged (incremental), 1,964 left; 1,890 comments (224 review comments) on 1,132 items. At
about 930 issues per sync the backlog of this account clears in two more hourly syncs. `wing
sources search grasshopper` finds a pull request last updated 2026-06-02 by its review comment on
`.github/workflows/ci.yml:24`.)
- [x] Sources created with 1.0.x search their comments after the update (ADAPT-027)
(Two parts. WingDrive rebuilds the source's search index when an update adds a search field
(ADAPT-027). The adapter records which comments its cursor fetched (`comments_v`): a cursor from
1.0 or 1.1 lists every issue once more, so issues that did not change since also get their
comments, over as many syncs as the 10 minute comment budget needs.)
- [x] Closed or transferred items updated, deleted ones removed (repositories re-listed each sync; issues updated by `since`)

## Acceptance Criteria

- [x] Lives in `bernardopg/wingdrive-adapters` under `adapters/<id>/`, created from the template (ADAPT-008), with README, license, icon and tests
      (2026-12-02: `adapters/<id>/` in the registry holds `adapter.toml`, `README.md`,
      `README.pt.md`, `icon.svg`, `fixtures/`, `tests/` and `sync.py`; the license is the
      repository's `LICENSE`, and the Python template is `templates/python`)
- [x] Published through a reviewed pull request that Wingbot's checks (ADAPT-007) pass, like any third-party adapter
      (1.0.4 through bernardopg/wingdrive-adapters#13: Structure, Code scan, Adapter tests and
      Contract harness pass, Wingbot's comment shows them; published in index 15)
- [x] Installs from the store in the desktop app and from `wing adapters install <id>`
      (2026-12-05, packaged `wingdrive-bin` 3.13.0, isolated instances under Xvfb with a fake HOME
      whose `hosts.yml` holds only `user:`: the app's store showed index 19 with GitHub v1.2.0,
      **Install** listed `hosts.yml`, `api.github.com` and the `token` secret and installed 1.2.0;
      in a second instance `wing adapters install github` asked for the same permissions and
      printed "Installed github 1.2.0". Screenshot `docs/public/WingAdapterGitHubInstall.webp`.)
- [x] Defaults: the source path or account is detected on Linux and macOS (and Windows once ADAPT-002 lands); a wrong value fails `sources.create` with a message that names the field
      (2026-11-28: the user name comes from the GitHub CLI's `hosts.yml`, tested with a fake HOME on
      Linux, macOS and Windows runners. Left: `sources.create` checks paths and required fields,
      not formats, so a user name with a space only fails at the first sync ("username is not a
      GitHub user name"). A manifest `pattern` for string fields, checked by `sources.create`,
      would cover it.)
      (2026-12-05: config fields take `pattern`, a regular expression the whole value must match.
      With the dev daemon and 1.2.1 from `WINGDRIVE_DEV_ADAPTERS`, `wing sources add github` answers
      "Invalid input: config.username: GitHub user: bernardo pg is not in the expected format" for
      `bernardo pg`, `https://github.com/bernardopg` and `-bernardopg` and adds `bernardopg`;
      `wing sources update` refuses `ana silva` the same way. The form refuses it before sending, and a
      manifest whose pattern does not compile fails to parse, so `wing adapter validate` reports
      it. GitHub 1.2.1 declares `[A-Za-z0-9][A-Za-z0-9-]{0,38}`, the rule `sync.py` applies, in
      bernardopg/wingdrive-adapters#18. Releases up to 3.13 ignore the key.)
- [x] Declares only the permissions it uses (ADAPT-009); runs with network off unless it declares hosts
      (Wingbot's code scan passes: `api.github.com` is its only host, `~/.config/gh/hosts.yml` its only
      read path, `token` its only secret. It declares a host, so the sandbox gives it network; its
      harness cases replay recorded answers and pass in CI without network)
- [x] Sync is incremental: a second run with no changes writes nothing new, a changed item is updated in place, and an item removed upstream is removed from the source
      (2026-11-28, `wingdrive-bin` 3.8.2, isolated instance, account `bernardopg` without a token:
      291 items, second run "0 upserted, 0 deleted". With the `gh` token, 1.0.3: first run 3994
      upserted in 195 s, 3992 items (65 owned and 239 starred repositories, 73 issues, 3615 pull
      requests: 45 open, 682 closed, 2961 merged); second run "10 upserted, 0 deleted" in 9.8 s:
      repositories pushed in that minute and the last pull request again (`since` is inclusive),
      each rewritten in place, plus one new pull request. Unstarring `earthtojake/text-to-cad`:
      "1 deleted", the record gone; starring it again brought it back. The token was in no file of
      the instance's data folder. After the store update to 1.0.4, the next sync reused the cursor:
      "10 upserted, 0 deleted".)
- [x] Items show in Sources > source > items with title, subtitle, date and preview, and are found by the library search
      (2026-11-28: each source has its own FTS index (`harness` matches 51 items of the token
      source). ADAPT-026: on an isolated `wing-server` with github 1.1.0 from the store, synced
      from a local fake API (synthetic user `ana`: 3 repositories, 1 star, 4 issues and pull
      requests), the list shows title, repository, date and text, and the Library search finds
      `harness` in an issue and a repository; the issue opens in its source with date and
      `issue:1101`.)
      (2026-11-28: each source has its own FTS index (`harness` matches 51 items of the token
      source), but the library search (`search.files`) does not query sources:
      `ArchiveEngine::search` has no caller in the core. ADAPT-026 adds it.)
- [x] Script tests with fixtures cover parsing, cursors, deletions and malformed input, and the contract harness (ADAPT-003) passes in the adapter's CI (14 tests against a local fake API; since 1.0.4, five harness cases replay recorded API answers from `fixtures/<case>/api`, 5 of 5 in the registry's Validate run 46165091592)
- [x] Real proof on the author's machine: install from the store, sync of real data with item counts, second run idempotent, items opened in the desktop app (screenshot in the PR)
      (2026-11-28: `wing adapters install github` from store index 9 installed 1.0.3; the syncs
      above, with and without a token.)
      (2026-12-05, packaged 3.13.0 desktop app, GitHub 1.2.0 installed from its store, account
      `bernardopg` with the `gh` token typed into the form. **Add & Sync**: 5,808 upserted in 945 s,
      about 1,490 requests, 5,273 items, 1,891 issues left in `comments_pending`. Then 1,556
      upserted in 610 s; 1,192 in 609 s (1,647 requests, 733 left); 2,330 in 336 s (911 requests,
      none left; 9,009 records: 305 repositories, 77 issues, 3,821 pull requests and 4,806
      comments, 252 of them review comments). Next run: 11 upserted, 0 deleted in 10.1 s with 8
      requests, 9,009 records, the repositories pushed since and the inclusive `since` rewritten in
      place. Items open beside the list with date, `issue:<id>` and text; screenshot
      `docs/public/WingAdapterGitHubItem.webp`.)
- [x] Store listing on wingdrive.org/adapters and a user page (EN and PT) with setup, what is indexed and privacy notes
      (2026-11-28: wingdrive.org/adapters/github and /pt/adapters/github list the adapter with install
      steps (app and `wing adapters install github`) and its README, with the Setup, Data and Privacy
      sections in English and Configuração, Dados e Privacidade in Portuguese. The site rebuilds from
      the latest index, so index 16 reaches it at the next build.)
