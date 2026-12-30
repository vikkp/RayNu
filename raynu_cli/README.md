# raynu CLI

Operator client for the RayNu-V REST API (ADR-021 E13). It runs on the
operator's macOS or Linux machine. The hypervisor host stays shell-less, and
this crate is never part of the firmware build.

```bash
cargo build --release -p raynu-cli
./target/release/raynu --help
```

## Getting started

```bash
raynu login --host https://10.99.99.223:8443 --pin-sha256 <sha256-of-host-cert> --user admin
raynu host overview
raynu guest list
raynu --json disk list | jq .
```

`raynu <command> --help` describes each command. An `https://` URL without a
port uses 443, so include `:8443` for a standard RayNu-V host.

## Trust

Certificates are verified by default against the system CA bundle. For a
self-signed host certificate pass `--cacert <pem-or-der>` or
`--pin-sha256 <hex>`. `--insecure` turns verification off and prints a
warning. `http://` URLs work for lab use.

## Configuration

Profiles live in `$RAYNU_CONFIG`, `$XDG_CONFIG_HOME/raynu/config.toml`, or
`~/.config/raynu/config.toml`, readable only by the owner (mode 0600).
Flags override environment variables, which override the profile:
`RAYNU_HOST`, `RAYNU_TOKEN`, `RAYNU_PROFILE`, `RAYNU_CACERT`,
`RAYNU_PIN_SHA256`, `RAYNU_TIMEOUT`. A saved token is only sent to the host
it was saved for.

Passwords come from `--password-stdin`, `RAYNU_PASSWORD` (or
`RAYNU_IDRAC_PASSWORD`), or a hidden prompt. The session token is kept only
in the config file; `raynu --json login` prints it as `<redacted>`.

## Uploads

`raynu iso upload` and `raynu host update upload` send every chunk over one
keep-alive connection. After a dropped connection an ISO upload resumes from
the server's offset and a firmware upload restarts from the beginning.

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Local I/O, config, or verification error |
| 2 | Usage error |
| 3 | Authentication error |
| 4 | TLS, network, or timeout error |
| 5 | Request rejected by the API |

## Tests

`./tools/e13-cli-smoke.sh` runs the tests and builds the release binary.
