# Versioning and compatibility

The specification is versioned `MAJOR.MINOR.PATCH` (SemVer). A document's `version` field carries only `MAJOR.MINOR`, because patch releases change specification text only, never structure.

## From 1.0

- A **minor** version only adds optional fields or new values to an existing enumeration (for example a new `audio.timeline` name or a new phrase label). Documents that are valid under 1.N stay valid under 1.(N+1).
- A **major** version is any other change: removing or renaming a field, making an optional field required, changing the meaning of a value, or tightening a rule.
- A **patch** release fixes wording, examples or typos.

## Reader rules

- Readers MUST refuse a document whose major version they do not know.
- Readers MUST ignore unknown fields in a document of a newer minor version of a major version they know, and tools that rewrite such documents SHOULD keep those fields.
- Readers MUST NOT apply positions from an unknown `audio.timeline`; they keep the track and can still use its other data.

## Schema rules

- Core objects set `additionalProperties: false` at their own version. The only place free-form data is allowed is `ext`.
- A validator checks a newer-minor document against the newest schema it knows with the same major version, and reports unknown fields as warnings instead of failures. The reference validator implements this.
- Schema `$id`s are stable: `https://openanalysis.dev/schema/<MAJOR>.<MINOR>/<name>.schema.json`. A schema file at a given `$id` never changes meaning; a new minor gets a new directory-style `$id`.
- This repository carries the current schema in `schema/`. It describes spec 1.1 (draft); every 1.0 document is valid against it.

## Deprecation

A field is deprecated in a minor version (still valid, flagged in the specification and the changelog) and can only be removed in the next major version, at least 12 months later.
