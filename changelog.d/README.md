# Unreleased changes

One file per `CHANGELOG.md` bullet, so concurrent branches never touch the same
lines. `mise run changelog <version>` folds them into `CHANGELOG.md` at release
and deletes them.

Name a file `<issue>-<slug>.<section>.md`, where `<section>` is `added`,
`changed` or `fixed` (for example `257-fiql-backslash.changed.md`). It holds
the bullet exactly as it will appear, wrapped at 80 columns:

```markdown
- A backslash in a quoted FIQL value now escapes the next character, as in
  hawkBit 1.2.2 (#257)
```

The bullet rules in `CLAUDE.md` still apply: one line per change with its
issue number, and anything an operator must act on goes in `changed` with the
remedy.
