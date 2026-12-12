# Running with Docker Compose

The `docker/` directory has a Dockerfile and Compose files. The base file runs
raptor on its own, and each overlay adds a backing service:

| File | Adds |
|---|---|
| `compose.yaml` | raptor with SQLite and artifacts on the `raptor-data` volume |
| `compose.postgres.yaml` | a Postgres 18 database in place of SQLite |
| `compose.rustfs.yaml` | a [RustFS](https://rustfs.com) bucket in place of the artifact volume, created on first start |

The overlays are independent, so any combination works. The image is built from
source with the same features as the Debian package: the embedded web console
and OTLP export.

## First start

```console
$ cd docker
$ cp .env.example .env               # pick the stack; set any service passwords
$ cp raptor.env.example raptor.env   # raptor's own settings
$ docker compose build
$ docker run --rm -it raptor:local hash-password   # type a password, copy the hash
$ $EDITOR raptor.env                 # paste the hash, set the gateway token
$ docker compose up -d
```

The web console is at `http://localhost:8088/ui`.

Keep the single quotes around `RAPTOR_MGMT__PASSWORD_HASH` in `raptor.env`. The
argon2 hash contains `$`, which Compose would otherwise treat as a variable.

## Choosing the stack

`COMPOSE_FILE` in `.env` lists the files to use, separated by `:`. With it set,
plain `docker compose up -d` runs that stack:

```sh
COMPOSE_FILE=compose.yaml:compose.postgres.yaml:compose.rustfs.yaml
POSTGRES_PASSWORD=...        # URL-safe characters only
RUSTFS_ACCESS_KEY=raptor
RUSTFS_SECRET_KEY=...
```

Or pass the files explicitly:

```console
$ docker compose -f compose.yaml -f compose.postgres.yaml up -d
```

An overlay refuses to start until its variables are set. Variables in your
shell take precedence over `.env`.

## Configuration

raptor in the container is configured through `RAPTOR_*` environment variables
(see [Environment overrides](../reference/configuration.md#environment-overrides)):

- `raptor.env` holds raptor's settings and secrets: the admin hash, DDI auth,
  `RAPTOR_URL` and anything else from the
  [configuration reference](../reference/configuration.md).
- The image sets the bind address, `database_url` and `artifact_dir` to paths
  on the `/var/lib/raptor` volume, and the overlays replace the database and
  storage settings.

To use a TOML file as well, uncomment the `raptor.toml` mount in
`compose.yaml`. The container reads it from `/etc/raptor/raptor.toml`, and
environment variables still win over it.

## Data

| Volume | Holds |
|---|---|
| `raptor-data` | SQLite database and artifact blobs (only uploads in flight with the RustFS overlay) |
| `postgres-data` | Postgres data |
| `rustfs-data` | RustFS bucket data |

Only raptor's port is published. Postgres and RustFS are reachable only on the
Compose network. raptor serves plain HTTP, so in production put a
TLS-terminating reverse proxy in front of it.

To move an existing stack's artifacts into RustFS, start RustFS and run the
backfill before switching raptor over:

```console
$ docker compose -f compose.yaml -f compose.rustfs.yaml run --rm raptor storage-backfill --config /etc/raptor/raptor.toml
```

The backfill copies every blob from `/var/lib/raptor/artifacts` into the bucket
and leaves the local copies in place.
