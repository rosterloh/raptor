# Filtering with FIQL

Every Management API list endpoint accepts a `q=` query in **FIQL** (Feed Item
Query Language, the same dialect hawkBit uses, also called RSQL). raptor compiles
it to a database query.

## Grammar

**Comparison operators:**

| Operator | Meaning |
|---|---|
| `==` | equal (supports `*` wildcards → SQL `LIKE`) |
| `!=` | not equal (supports `*` wildcards) |
| `=lt=` | less than |
| `=le=` | less than or equal |
| `=gt=` | greater than |
| `=ge=` | greater than or equal |
| `=in=` | in a list: `field=in=(a,b,c)` |
| `=out=` | not in a list |

**Logical operators:**

- `;` — AND
- `,` — OR
- AND binds tighter than OR; use parentheses to group.

**Wildcards:** `*` in a value becomes a SQL `LIKE` wildcard, so
`controllerId==dev-*` matches everything starting with `dev-`. `%` and `_` in a
value match themselves. A value with no wildcard is an exact match.

**Escaping** works on two levels, as in hawkBit 1.2.2:

1. In a quoted value (`'...'` or `"..."`) a backslash escapes the next
   character: `\"` is `"`, `\\` is `\`. An unquoted value keeps its
   backslashes as they are.
2. Then `\*` is a literal `*`, not a wildcard. A backslash before any other
   character is an ordinary character, and `\\*` is a literal `\*`.

| Query | Matches names |
|---|---|
| `name==ccu\*` | equal to `ccu*` |
| `name=="ccu\\*"` | equal to `ccu*` |
| `name=="ccu\\**"` | starting with `ccu*` |
| `name=="ccu\*"` | starting with `ccu` (the quotes turn `\*` into `*`) |
| `name==*50%_*` | containing `50%_` (URL-encode `%` as `%25`) |

**Case:** as in hawkBit, text comparisons (`==`, `!=`, `=in=`, `=out=`, with or
without wildcards) ignore case, on SQLite and Postgres alike.

**Types:** numeric fields (ids, `lastControllerRequestAt`, timestamps) take
integers and boolean fields `true`/`false`; any other value is a `400`.

## Examples

```
updateStatus==error
controllerId==beta-*
updateStatus=in=(pending,error)
name==prod-* ; updateStatus==in_sync
updateStatus==error , updateStatus==pending
```

URL-encode the query when passing it on the command line:

```bash
curl -u admin:pw 'localhost:8088/rest/v1/targets?q=updateStatus%3D%3Derror'
```

## Filterable fields

Each resource exposes its own field map; an unknown field returns `400 Bad
Request`. Common maps:

- **targets** — `id`/`controllerId`, `name`, `description`, `updateStatus`,
  `lastControllerRequestAt`, `address`, `group`, `autoConfirm`, `tag`
  (`tag.id`, `tag.name`), `assignedDS.*`, `installedDS.*`, `attribute.<key>`
- **distribution sets** — `id`, `name`, `version`, `description`, `complete`,
  `tag` (`tag.id`, `tag.name`), `type` (`type.id`, `type.key`, `type.name`)
- **target tags / DS tags** — `id`, `name`, `description`, `colour`
- **actions** — `id`, `active`, `detailStatus`, `createdAt`, `lastModifiedAt`,
  `lastStatusCode`, `externalRef`, `distributionSet.*`
- **rollouts** — `id`, `name`, `status`, `distributionSet.*`
- **target filters** — `id`, `name`, `autoAssignDistributionSet.*`

`.*` marks a [referenced distribution set](#referenced-distribution-sets).

Boolean fields (e.g. `active`) accept `true`/`false` and compile to typed boolean
comparisons.

## The `tag` field

`tag` is not a column but a membership test against the entity's tags, so it
only accepts `==`, `!=`, `=in=` and `=out=` — the ordering operators return
`400`. Negation applies to the membership, not the tag name: `tag!=beta` means
"not tagged beta", so a target tagged both `beta` and `stable` is excluded.

As in hawkBit 1.2, `tag.id` matches by tag id, which stays put when a tag is
renamed, and `tag.name` by name; plain `tag` is `tag.name`.

```
tag==beta                        # targets tagged beta
tag.id==11                       # targets carrying tag 11
tag!=beta                        # targets not tagged beta
tag=in=(beta,canary)             # tagged with either
tag==beta ; updateStatus==error  # tagged beta and in error
```

The same term works on `/rest/v1/distributionsets` and inside saved target
filter queries (and therefore rollout target filters).

## Referenced distribution sets

Fields that point at a distribution set take a sub-attribute: `id`, `name`,
`version`, or the set's type as `type.id`, `type.key` or `type.name`. Plain
`type` is `type.key`, as in hawkBit, so `distributionSet.type==os` is
`distributionSet.type.key==os`. The set itself needs a sub-attribute:
`assignedDS==x` is a `400`.

| Field | On | Sub-attributes |
|---|---|---|
| `assignedDS.`, `installedDS.` | targets | `id`, `name`, `version`, `type…` |
| `distributionSet.` | actions, rollouts | `id`, `name`, `version`, `type…` |
| `autoAssignDistributionSet.` | target filters | `id`, `name`, `version` |
| `type` | distribution sets | `type`, `type.id`, `type.key`, `type.name` |

```
assignedDS.id==42                     # targets assigned set 42
installedDS.type==os                  # targets running an `os` set
distributionSet.name==release-*       # actions or rollouts of release sets
autoAssignDistributionSet.version==2.*
```

`!=` and `=out=` also match an entity that references no set, as hawkBit's
join does: `assignedDS.type!=os` includes targets with nothing assigned. Field
names here match case-insensitively (`ASSIGNEDDS.ID==42` works), as in
hawkBit.

## The `attribute.<key>` field

Targets report free-form key/value attributes (`configData` — `zephyr`,
`hw_revision`, `kernel`, `rauc_slot`, ...). Prefix a key with `attribute.` to
filter on it, the same way `tag==` reaches the tag join table:

```
attribute.hw_revision==rev-C                          # exact match
attribute.hw_revision==rev-*                           # wildcard
attribute.kernel==6.6 ; updateStatus==error             # combined with a column
```

An unknown key matches no targets rather than returning `400` — attributes are
free-form and vary by device class, so there is nothing to validate against.
This works on the target list, saved target filters and rollouts, since all
three share the same query compiler.

## Where FIQL is used

Beyond `q=` on list endpoints, the same grammar drives:

- **Rollout** target selection (`targetFilterQuery`).
- **Target filter** queries and their auto-assignment matching.

The query is validated when a rollout or target filter is created, so an invalid
expression is rejected up front rather than failing silently later.
