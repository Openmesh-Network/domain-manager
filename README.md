# Domain Manager

A single Rust binary and two Nix flakes for managing DNS records of
(sub)domains under an operator-owned DNS zone.

- Ownership and records live in PostgreSQL.
- CoreDNS serves them through
  [`pdsql`](https://github.com/wenerme/coredns-pdsql).
- Every HTTP route is behind [xnode-auth](https://github.com/Openmesh-Network/xnode-auth);
  the authenticated identity becomes the owner.
- Only one-level subdomains under the configured DNS zone are managed.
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

The DNS base domain (`services.domain-manager.domain`) is independent of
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

            # DNS zone served by this service. This is separate from the REST
            # API domain in xnode-config/domain.
            services.domain-manager.domain = "dns.example.com";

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
is enabled by default; set `services.domain-manager.domain` to the DNS
zone it should serve. Without that value, xnode-auth and the reverse proxy are
still configured, but no DNS zone or `pdsql` plugin is added.

### What the root flake sets

- A Unix socket at `/run/domain-manager/domain-manager.sock`,
  exposed through `xnode.reverse-proxy.https` on the domain read from
  `xnode-config/domain`.
- xnode-auth for `/` on that domain. The API reads the injected
  `xnode-auth-user` header.

The root flake grants no xnode-auth roles by default: without `userPatterns`,
nobody is authorized to use the management API. The deployment decides who gets
access — everyone (`patterns = [ ".*" ]`) or only its own backend.

The root flake does not set `services.domain-manager.domain`.

### What the app module sets

The DNS settings are app module options applied by their `does` functions when
`domain` is non-empty:

- `xnode.dns.plugins` with the `pdsql` plugin pinned to commit
  `e38d2e920da88b72654f5bf501277c22c1b1a962`. No `position.before = "forward"`
  is configured: the zone is authoritative and has no `forward` plugin.
- `xnode.dns.zones.${services.domain-manager.domain}.plugins` with:

  ```coredns
  pdsql postgres "postgres://xnode-dns@localhost/domain-manager?host=/run/postgresql"
  ```

- `xnode.dns.vendorHash` forced to
  `sha256-9uzUYzyBOJD4CkwjaJIXbplcyIuRKJRmCsOI6jx1Z9Q=`, covering XnodeOS v2's
  built-in plugins, Yggdrasil's plugins, and `pdsql`.
- CoreDNS ordering after `postgresql.target` and
  `domain-manager-migrate.service`.

## App flake module options

Import `domain-manager/nixosModules.default` to run the service; DNS
wiring is included when `domain` is set:

| Option                         | Default                                           | Purpose                                                |
| ------------------------------ | ------------------------------------------------- | ------------------------------------------------------ |
| `socket`                       | `/run/domain-manager/domain-manager.sock`         | Unix socket the API listens on.                        |
| `domain`                       | `""`                                              | DNS zone served by `pdsql`; empty disables DNS wiring. |
| `verbosity`                    | `"info"`                                          | `RUST_LOG` value.                                      |
| `database.url`                 | derived from local PostgreSQL                     | PostgreSQL DSN.                                        |
| `database.local.postgres`      | `true`                                            | Configure local PostgreSQL with peer authentication.   |
| `unit.runtimeDirectory.enable` | `true`                                            | Create the socket runtime directory.                   |
| `unit.runtimeDirectory.mode`   | `0700`                                            | Runtime directory mode.                                |
| `dns.plugins`                  | `[ pdsql ]`                                       | CoreDNS external plugins for the zone.                 |
| `dns.vendorHash`               | `sha256-9uzUYzyBOJD4CkwjaJIXbplcyIuRKJRmCsOI6jx1Z9Q=` | Forced CoreDNS vendor hash.                          |
| `dns.zone.plugins`             | pdsql                                             | Zone plugin block.                                     |

The API service always waits for `domain-manager-migrate.service`. When
`domain` is set, `coredns.service` waits for that unit and `postgresql.target`,
so CoreDNS never queries tables that do not exist yet.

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
domain-manager                 # serve on $SOCKET
domain-manager serve           # same
domain-manager migrate         # apply migrations
domain-manager import-zones --domain example.com --dir /var/lib/domain-manager/zones
```

Environment variables supplied by the module:

| Variable       | Purpose                                                                                |
| -------------- | -------------------------------------------------------------------------------------- |
| `DATABASE_URL` | PostgreSQL DSN. Required for every command.                                            |
| `DOMAIN`       | DNS base domain. Required for `serve`; optional for `import-zones` if `--domain` is given. |
| `SOCKET`       | Unix socket path for `serve`.                                                          |
| `RUST_LOG`     | Log filter.                                                                            |

## HTTP API

All routes are under `/api/subdomains/{subdomain}` and require authentication
through xnode-auth. `{subdomain}` is one label under the configured DNS zone;
deeper names are managed as records inside that subdomain. Record reads are
restricted to the owner of that subdomain. Any authenticated identity may own a
subdomain, including `ip:` identities.

| Method | Path                                              | Body               | Result                                    |
| ------ | ------------------------------------------------- | ------------------ | ----------------------------------------- |
| `GET`  | `/api/subdomains/{subdomain}/available`           | –                  | `{"available": bool, "subdomain": "..."}` |
| `GET`  | `/api/subdomains/{subdomain}/records`             | –                  | `{"records": [...]}`                      |
| `POST` | `/api/subdomains/{subdomain}/reserve`             | –                  | Set the owner only.                       |
| `POST` | `/api/subdomains/{subdomain}/records/add`         | record object      | Add a record.                             |
| `POST` | `/api/subdomains/{subdomain}/records/{id}/update` | record object      | Replace a record.                         |
| `POST` | `/api/subdomains/{subdomain}/records/{id}/remove` | –                  | Disable a record.                         |
| `POST` | `/api/subdomains/{subdomain}/transfer`            | `{"owner": "..."}` | Transfer exact ownership.                 |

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
