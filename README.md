# Domain Manager

A single Rust binary and two Nix flakes for managing DNS records of
(sub)domains under operator-owned DNS zones.

- Ownership and records live in PostgreSQL.
- CoreDNS serves them through
  [`pdsql`](https://github.com/wenerme/coredns-pdsql).
- Every HTTP route is behind [xnode-auth](https://github.com/Openmesh-Network/xnode-auth);
  the authenticated identity becomes the owner.
- One or more base DNS zones are served; only one-level subdomains under each
  configured zone are managed.
  Deeper names belong to that subdomain's owner and cannot be owned separately.
- Transfers apply to that exact one-level subdomain.
- `SOA` records are rejected, because the operator owns the authoritative zone.
  Every other DNS record type is accepted.

## Repository layout

```text
flake.nix                       # deployment composition (root flake)
domain-manager/                 # Rust application flake and source
  flake.nix                     # xnode-builders package + NixOS module
  src/                          # single binary crate
  migrations/                   # embedded sqlx migrations
```

The root flake reads the REST API domain from `${xnode.xnode-config}/domain`. It
imports XnodeOS's `app` module (which provides the `xnode.dns` options) and the
app flake's NixOS module, then configures xnode-auth and `xnode.reverse-proxy`
for that domain. The app module configures DNS through its own options: it adds
the `pdsql` plugin, creates the authoritative zone, and orders CoreDNS after the
database migration.

The DNS base domains (`services.domain-manager.settings.domains`) are independent of
the REST API domain from `xnode-config/domain`; they do not have to match.

The app flake has no XnodeOS input and does not import `nixosModules.dns`; it
assumes the XnodeOS `app` module is already imported, as the root flake does.

## Deployment

```nix
{
  inputs = {
    app.url = "github:Openmesh-Network/domain-manager";
    nixpkgs.follows = "app/nixpkgs";
  };

  outputs = inputs: {
    nixosConfigurations.xnode = inputs.nixpkgs.lib.nixosSystem {
      modules = [
        inputs.app.nixosModules.default
        (
          { pkgs, ... }@args:
          {
            xnode.xnode-config = ./xnode-config;

            # START USER CONFIG

            # DNS zones served by this service. This is separate from the REST
            # API domain in xnode-config/domain.
            # services.domain-manager.settings.domains = [ "dns.example.com" ];

            # Grant access to the management API, e.g. to everyone:
            services.xnode-auth.domains."<api-domain>" = {
              userPatterns = [
                { patterns = [ ".*" ]; roles = [ "user" ]; }
              ];
              roles."user".pathPatterns = [ [ ".*" ] ];
            };

            # END USER CONFIG
          }
        )
      ];
    };
  };
}
```

The root module exposes the API socket through the REST API domain. The service
is enabled by default; set `services.domain-manager.settings.domains` to the DNS
zones it should serve. Without any value, xnode-auth and the reverse proxy are
still configured and the API still runs, but no DNS zone is added and every
domain is rejected.

### What the root flake sets

- A Unix socket at `/run/domain-manager/domain-manager.sock`,
  exposed through `xnode.reverse-proxy.https` on the domain read from
  `xnode-config/domain`.
- xnode-auth for `/` on that domain. The API reads the injected
  `xnode-auth-user` header.

The root flake grants no xnode-auth roles by default: without `userPatterns`,
nobody is authorized to use the management API. The deployment decides who gets
access — everyone (`patterns = [ ".*" ]`) or only its own backend.

The root flake does not set `services.domain-manager.settings.domains`.

### What the app module sets

The DNS settings are app module options applied by their `does` functions:

- `xnode.dns.plugins` with the `pdsql` plugin pinned to commit
  `e38d2e920da88b72654f5bf501277c22c1b1a962`. No `position.before = "forward"`
  is configured: each zone is authoritative and has no `forward` plugin.
- `xnode.dns.zones.<zone>.plugins` for every zone in
  `services.domain-manager.settings.domains`, with:

  ```coredns
  pdsql postgres "postgres://xnode-dns@localhost/domain-manager?host=/run/postgresql"
  ```

- `xnode.dns.vendorHash` forced to
  `sha256-9uzUYzyBOJD4CkwjaJIXbplcyIuRKJRmCsOI6jx1Z9Q=`, covering XnodeOS v2's
  built-in plugins, Yggdrasil's plugins, and `pdsql`.
- CoreDNS ordering after `postgresql.target` and
  `domain-manager-migrate.service`.

## App flake module options

Import `domain-manager/nixosModules.default` to run the service; one DNS
zone is wired per entry of `settings.domains`:

| Option                         | Default                                           | Purpose                                                |
| ------------------------------ | ------------------------------------------------- | ------------------------------------------------------ |
| `settings.socket`              | `/run/domain-manager/domain-manager.sock`         | Unix socket the API listens on.                        |
| `settings.domains`             | `[ ]`                                             | DNS zones served by `pdsql`; empty serves no zones.     |
| `settings.database_url`        | derived from local PostgreSQL                     | PostgreSQL DSN.                                        |
| `verbosity`                    | `"info"`                                          | `RUST_LOG` value (read by env_logger, not the settings). |
| `database.local.postgres`      | `true`                                            | Configure local PostgreSQL with peer authentication.   |
| `unit.runtimeDirectory.enable` | `true`                                            | Create the socket runtime directory.                   |
| `unit.runtimeDirectory.mode`   | `0700`                                            | Runtime directory mode.                                |
| `dns.plugins`                  | `[ pdsql ]`                                       | CoreDNS external plugins for the zone.                 |
| `dns.vendorHash`               | `sha256-9uzUYzyBOJD4CkwjaJIXbplcyIuRKJRmCsOI6jx1Z9Q=` | Forced CoreDNS vendor hash.                          |
| `dns.zone.plugins`             | pdsql                                             | Zone plugin block.                                     |

The `settings` submodule is passed to the binary as a single JSON object in the
`DOMAIN_MANAGER_SETTINGS` environment variable, e.g.:

```json
{
  "socket": "/run/domain-manager/domain-manager.sock",
  "domains": ["dns.example.com"],
  "database_url": "postgres://domain-manager@localhost/domain-manager?host=/run/postgresql"
}
```

The API service always waits for `domain-manager-migrate.service`;
`coredns.service` waits for that unit and `postgresql.target`, so CoreDNS
never queries tables that do not exist yet.

When `database.local.postgres` is enabled, the module creates:

- database `domain-manager`;
- system user and database owner `domain-manager`;
- read-only database role `xnode-dns` (CoreDNS's system user).

The module leaves `services.postgresql.authentication` at the NixOS default.
That is sufficient because peer authentication maps each OS user to a database
role with the same name:

- the API runs as `domain-manager` and connects as `domain-manager`;
- CoreDNS runs as `xnode-dns` and connects as `xnode-dns`;
- NixOS's ident map maps the `postgres` OS user to the `postgres` role.

The effective rules are:

```text
local all postgres         peer map=postgres
local all all              peer
host  all all 127.0.0.1/32 md5
host  all all ::1/128      md5
```

No custom `sameuser` rule is needed. `local all all peer` covers both service
users, while `sameuser` would not match CoreDNS anyway because its database name
and role name differ. The `host` rules only matter if `enableTCPIP` is enabled.

The API connects with:

```text
postgres://domain-manager@localhost/domain-manager?host=/run/postgresql
```

## Database and migration

`domain-manager migrate` applies the embedded sqlx migrations. A oneshot
`domain-manager-migrate.service` runs it after `postgresql.target`; the
API service and `coredns.service` wait for that unit.

The initial migration creates the PowerDNS-generic-SQL tables `domains` and
`records`, an `owners` table, and grants `SELECT` on the DNS tables to
`xnode-dns`. It is generated by `cargo sqlx migrate add init` and embedded at
compile time.

## CLI

The binary defaults to `serve` when no subcommand is given.

```sh
domain-manager                 # serve on the configured socket
domain-manager serve           # same
domain-manager migrate         # apply migrations
domain-manager import-zones --domain example.com --dir /var/lib/domain-manager/zones
```

When serving multiple domains, run `import-zones` once per base domain.

Environment variables supplied by the module:

| Variable                | Purpose                                                                |
| ----------------------- | ---------------------------------------------------------------------- |
| `DOMAIN_MANAGER_SETTINGS` | JSON settings object (see above). Required for every command.        |
| `RUST_LOG`              | Log filter for env_logger. Optional.                                   |

## HTTP API

All routes are under `/api/domains/{domain}/subdomains/{subdomain}` and require
authentication through xnode-auth. `{domain}` must be one of the configured
base domains; `{subdomain}` is one label under that zone (the full FQDN is also
accepted). Deeper names are managed as records inside that subdomain. Record
reads are restricted to the owner of that subdomain. Any authenticated identity
may own a subdomain, including `ip:` identities.

| Method | Path                                                            | Body               | Result                                    |
| ------ | --------------------------------------------------------------- | ------------------ | ----------------------------------------- |
| `GET`  | `/api/domains/{domain}/subdomains/{subdomain}/available`        | –                  | `{"available": bool, "subdomain": "..."}` |
| `GET`  | `/api/domains/{domain}/subdomains/{subdomain}/records`          | –                  | `{"records": [...]}`                      |
| `POST` | `/api/domains/{domain}/subdomains/{subdomain}/reserve`          | –                  | Set the owner only.                       |
| `POST` | `/api/domains/{domain}/subdomains/{subdomain}/records/add`      | record object      | Add a record.                             |
| `POST` | `/api/domains/{domain}/subdomains/{subdomain}/records/{id}/update` | record object   | Replace a record.                         |
| `POST` | `/api/domains/{domain}/subdomains/{subdomain}/records/{id}/remove` | –               | Disable a record.                         |
| `POST` | `/api/domains/{domain}/subdomains/{subdomain}/transfer`         | `{"owner": "..."}` | Transfer exact ownership.                 |

A record object:

```json
{
  "name": "@",
  "type": "A",
  "content": "192.0.2.10",
  "ttl": 3600,
  "prio": 0
}
```

- `reserve` only creates the ownership row; add records afterwards.
- `name` is relative to the subdomain: `@` is the subdomain apex, `www` is a
  deeper name inside the subdomain, `*` is a wildcard, and an absolute name
  inside the subdomain is also accepted.
- `type` is case-insensitive and stored uppercased. `SOA` is rejected.
- `ttl` defaults to `3600`; `prio` defaults to `0`.
- Add records through `/records/add`; the database assigns the record ID.

`GET .../available` is authenticated but does not expose records, so an
unauthenticated caller cannot enumerate anything.

## Legacy zone import

`import-zones` reads files named `db.<name>.<domain>` from `--dir`. `<name>` may
be one or more labels. It:

- converts `user ... TXT <identity>` into an `owners` row only when `<name>` is
  one label; an empty identity is stored as an empty owner;
- imports deeper files' records (for example `@ A`, `@ AAAA`, `* A`, `* AAAA`)
  without creating ownership, because they belong to the one-level subdomain's
  owner;
- skips the `user` marker itself, since it is metadata rather than a record;
- imports the remaining records, skipping `SOA`;
- avoids duplicating identical active records when run again;
- accepts record names only inside the file's own scope.

## Development

From the app flake directory:

```sh
cargo fmt --check
cargo test --locked
nix flake check
```

From the repository root:

```sh
nix flake check
```
