# Design notes

Notes for contributors on the two parts of the code whose behaviour you can't get from reading one file.

- [replay.md](replay.md): how the linter models the schema by replaying migrations, and what replay does not follow.
- [github-review-comments.md](github-review-comments.md): how `github-review` finds its own comments on a pull request and decides what to do with each.

These notes are not a specification. The code and its tests decide what the linter does. The notes are kept true by review: a change to replay or to the comment handling updates the note in the same pull request.

What users need to know is in `docs/` and in the rule pages under `src/rules/docs/`. Nothing here is published on the documentation site.
