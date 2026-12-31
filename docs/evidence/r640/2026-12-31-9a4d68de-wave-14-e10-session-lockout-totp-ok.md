# 2026-12-31 — Wave 14 E10 lived (session expiry, lockout, optional TOTP)

STATUS=closed

**E10 lived.** Concurrent operator sessions, idle and absolute expiry policy, failed-login lockout, and optional RFC 6238 TOTP lived on the R640 over HTTPS under UEFI Secure Boot. Wave 14 stays open (2 lived / 0 in flight / 10 planned: `E10` and `E13` lived). Wave 13 stays current. S1 stays 68 of 68. Final is 88 of 134 (1 in flight, 45 planned). GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). HDA stays **99%** and **0.0 months**. This is not a tag and not Final GA.

PR [#535](https://github.com/vikkp/RayNu/pull/535) (`cursor/wave-14-e10-session-lockout-totp`) merged to `main` with a regular merge as `462b6dd6e5a61406819fdee71b20c517b63b79aa`. The audited source HEAD `94795ed56d63ade6e42127f038c7956a66ae023f` is a parent of that merge.

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #535 (`cursor/wave-14-e10-session-lockout-totp`) |
| Merged `main` | `462b6dd6e5a61406819fdee71b20c517b63b79aa` (regular merge) |
| Audited source HEAD | `94795ed56d63ade6e42127f038c7956a66ae023f` |
| Live R640 build | SPA / COM2 stamp `build_sha=9a4d68de42b4` |
| CI | pull-request run [`52991207905`](https://github.com/vikkp/RayNu/actions/runs/52991207905) |
| Unsigned EFI | 4,307,968 B, SHA-256 `5c825d3f7492682a8e7f25d7fa90da4c7b1a71d717685d0d1dc9dcc6de38ff6e` |
| Signed stick | 4,309,536 B, SHA-256 `369198c299853638acb4a9a055f7d9ea316dac0c4a58c6e07d95ee4a69f2bcc6` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `369198c299853638acb4a9a055f7d9ea316dac0c4a58c6e07d95ee4a69f2bcc6` |
| Secure Boot | `sbverify`: `Signature verification OK` |
| `/app2.js` | `GET /app2.js` HTTP 200, `bytes=9630`, exact match to `94795ed5:assets/app2.js` |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot |
| Endpoint | `https://10.99.99.201:8443` |
| Running build | `build_sha=9a4d68de42b4`, CI run `52991207905` |
| Clock | `1798734509` |
| Ports | Dual LOM 3 SPA / LOM 4 Guest LAN UP 100 FULL |
| Guests | `raynusrv2` running on Node 0 `c0`/`c1`. All 9 guests intact. |

## Initial operator state

`GET /auth/operator`:

```json
{"ok":true,"set":true,"name":"vikkp","totp":false,"sessions":1,"idle_mins":30,"max_mins":480,"locked":false,"retry_after":0}
```

## Multi-session and single-session revocation

Concurrent sessions `T1` and `T2` were issued beside the browser session (`sessions=3`). Both tokens returned HTTP 200 on `GET /host/clock`.

`POST /auth/logout` on `T2` returned HTTP 200 `{"ok":true,"revoked":1}`. `T2` then returned HTTP 401. `T1` remained live and returned HTTP 200.

## Passive idle auth header

`GET /host/overview` and `GET /perc/metering` with `X-Raynu-Idle: 1` both returned HTTP 200.

## Session policy

| Request | Result |
|---------|--------|
| `POST /auth/session-policy` `{"idle_mins":45,"max_mins":240}` | HTTP 200 |
| `POST /auth/session-policy` `{"idle_mins":2,"max_mins":10}` | HTTP 400 `{"ok":false,"reason":"bad_policy"}` |
| `GET /auth/operator` after the valid save | `idle_mins=45` `max_mins=240` |
| Restore `{"idle_mins":30,"max_mins":480}` | HTTP 200 |

## RFC 6238 TOTP lifecycle

| Step | Result |
|------|--------|
| `POST /auth/totp/enroll` | `period=30`, `digits=6`, `secret_len=32`, `uri_prefix=otpauth://totp/RayNu-V` |
| `POST /auth/totp/confirm` | HTTP 200 `{"ok":true,"totp":true}` |
| Password-only login | HTTP 401 `{"ok":false,"reason":"totp_required"}` |
| Valid TOTP login | Succeeded (`sessions=3`, `totp=true`), then logged out cleanly (`revoked=1`) |
| Immediate replay of the same TOTP code | HTTP 401 `{"ok":false,"reason":"bad_totp"}` |
| `POST /auth/totp/disable` with password and the next step | HTTP 200 `{"ok":true,"totp":false}` |
| `GET /auth/operator` after disable | `totp=false` |

## Login lockout

Four failed logins returned HTTP 401. The fifth returned HTTP 429 `{"ok":false,"reason":"locked","retry_after":300}`. `GET /auth/operator` showed `locked=true` `retry_after=300`. A valid password while locked was refused with HTTP 429 `{"ok":false,"reason":"locked","retry_after":300}`. Existing session `T1` still logged out cleanly (HTTP 200 `revoked=1`).

## Scope honesty

1. Real wall-clock idle/absolute session expiration (5-30+ minutes) and POST /auth/logout/all were verified by mgmt/operator_test.rs host unit tests rather than exercised live in this session.
2. Cross-host-reboot persistence of the v2 operator sector (policy + TOTP secret at operator_lba) was verified by host unit tests rather than a second R640 reboot; live policy and TOTP enroll/disable persisted on LD1 and were restored to idle_mins=30, max_mins=480, totp=false.
3. raynu_cli logout server-side revocation (raynu_cli/src/app.rs) was verified via loopback E2E tests (raynu_cli/tests/e2e.rs) rather than rebuilt/invoked on Mac during this session; live session revocation was exercised directly via HTTPS POST /auth/logout.

## What this close does not do

**E10 lived.** Wave 14 stays open (2 lived / 0 in flight / 10 planned: `E10` and `E13` lived). Wave 13 stays current. S1 stays 68 of 68. Final is 88 of 134 (1 in flight, 45 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
