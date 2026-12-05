# Studio entitlement contract

This file defines the desktop entitlement format, its lease, and its renewal
behaviour. It is separate from Cloud subscriptions and does not impose a
licence restriction on GPL source builds.

## Signed token

The desktop accepts a UTF-8 JSON envelope with exactly these fields:

```json
{
  "key_id": "studio-v1",
  "payload": "<unpadded base64url of the original payload bytes>",
  "signature": "<unpadded base64url of the 64-byte Ed25519 signature>"
}
```

The decoded `payload` is the original UTF-8 JSON byte sequence. The signature
is verified strictly over those exact bytes; verification never reserializes
the JSON. The current payload is schema 3:

```json
{
  "schema_version": 3,
  "license_id": "550e8400-e29b-41d4-a716-446655440000",
  "product": "apexshot-studio",
  "issued_at": 1798761600,
  "updates_until": 1830297600,
  "install_id": "8f14e45f-ceea-467f-a1b2-3c5d6e7f8a9b",
  "licensee": "buyer@example.com",
  "devices_max": 3,
  "activation_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
  "lease_issued_at": 1798761600,
  "lease_expires_at": 1801353600
}
```

`license_id`, `install_id`, and `activation_id` are UUID strings. `product` is
exactly `apexshot-studio`. `issued_at`, `updates_until`, `lease_issued_at`, and
`lease_expires_at` are positive Unix UTC seconds stored as signed 64-bit
integers. `updates_until` must be greater than or equal to `issued_at`.
`lease_expires_at` must be greater than `lease_issued_at`, and the lease may
not run longer than 31 days. `licensee` is the current signed account email and
may change when the owner updates it. `devices_max` is 1 through 16.

Schemas 1 and 2 are compatibility formats:

- Schema 1 has no device binding, no lease, and no renewal path. It is accepted
  only when `issued_at` is before the device-binding cutoff
  (2026-11-23T00:00:00Z). Existing schema 1 tokens keep their original offline
  behaviour, but the service does not issue new ones.
- Schema 2 carries `install_id`, `licensee`, and `devices_max`, binds to that
  machine, and has no lease. It is accepted offline and is migrated to schema 3
  by the renewal helper when a connection is available.
- Schema 3 carries the schema 2 fields plus the signed activation and lease
  fields. Its lease is the only time-bounded offline authorization for final
  Studio output.

A schema 1 or 2 payload that carries any schema 3 field is rejected, and a
schema 3 payload missing a required field is rejected. Unknown fields,
malformed base64url, a wrong key id or product, an invalid UUID, or an invalid
signature reject the token. The payload carries no account credential or Cloud
tier.

The verifier uses `ed25519-dalek` 2.x. Production desktop builds contain only
the public verification key. The production signing seed never belongs in
this repository, desktop packages, logs, or release assets. Source tests use a
synthetic seed only in test-only code; it is not compiled into desktop builds.

## Build configuration and update eligibility

Official builds read these build-time environment variables:

- `APEXSHOT_STUDIO_VERIFY_KEY`: canonical unpadded base64url for exactly 32
  Ed25519 public-key bytes.
- `APEXSHOT_STUDIO_RELEASE_TIMESTAMP`: a positive `i64` Unix UTC seconds
  marker pinned for this official build.

Because the app reads these values with `option_env!` at compile time, a build
made without the pair ships with Studio configuration unavailable. The
repository's local build scripts (`reinstall-dev-deb.sh` and
`scripts/fedora-reinstall.sh`) resolve the pair through
`scripts/studio-build-env.sh`, checking the environment first, then the
untracked `.env`, then the repository variables via `gh`; they refuse to
compile without it. Set `APEXSHOT_ALLOW_NO_STUDIO=1` to explicitly opt out and
build without Studio configuration. The official workflows are unaffected.

The tag workflow validates both GitHub Actions repository variables before
building any release packages. One validated pair is passed to every package
build and recorded with the staged release. Promotion verifies that the draft
still matches the configured key fingerprint and marker and that the marker is
newer than the prior Studio release marker. It also rejects a changed
verification-key fingerprint until a token migration is designed, so replacing
the configured public key cannot silently invalidate existing licenses. Never
generate the marker from the desktop's runtime clock. Once compiled, a binary's
marker is immutable even if the repository variable changes later.

Studio output is eligible exactly when the official build's embedded release
timestamp is less than or equal to the token's `updates_until`. The app version
string and current wall clock do not affect update coverage. Update coverage is
independent of the lease: a covered build keeps working offline indefinitely
for legacy schema 1 and 2 tokens, and for schema 3 only while its signed lease
is current. A later build outside the period does not unlock Studio output.
Reinstalling a covered build restores access when the token is still within its
lease or after a successful renewal.

Update notices compare a verified license with the candidate release's
`STUDIO_RELEASE_METADATA.json` marker, and only when its schema and tag match
the release. GitHub's mutable publication date is not used as the build marker.
If that metadata is missing or invalid, the app says coverage is unknown and
continues to offer the update; a known uncovered release is also installable,
but the notice explains that Studio output will not work on it. Updates,
including security updates, are never blocked by this Studio warning.

If either build variable is missing or malformed, the Settings page reports
that Studio configuration is unavailable and Studio final output fails closed.
Free capture, editing, recording, project access, previews, and clean exports
remain unaffected. Local source builds with no official configuration still
work as the GPL program; this check is not a restriction on modifying or
redistributing the source.

## Lease and renewal

The service issues a 30-day lease, and the verifier rejects any lease longer than
31 days. Once `lease_expires_at` is reached, final Studio output is refused
until a renewal succeeds, apart from any free trial outputs the machine has
left. This is a time bound on the signed token, not an instant offline
revocation. Existing captures, projects, editing, previews, and free exports
continue to work, and the stored token is kept rather than deleted.

The desktop renews through the official endpoint
`https://api.apexshot.org/v1/studio/renew`. No sign-in or Cloud account is
needed. The request carries the stored signed envelope in its JSON body and the
response carries a new signed schema 3 envelope. The desktop verifies the
returned signature, schema, lease, and the original purchase identity before
replacing the stored token. When replacing a schema 3 token, the new token must
keep the same activation ID and may not move `lease_issued_at` backwards. The
signed licensee email may be refreshed from the owner's account.

Renewal is attempted automatically on Linux by the desktop startup helper,
which also covers a disabled tray, and by the tray daemon while it is alive,
and on Windows by the capture shell while it runs. The shared helper is due for
a schema 2 migration or when a schema 3 lease has seven days or less left,
including an expired lease. It does nothing for a missing token, a schema 1 token, or a
schema 3 token with more than seven days left. A private state file beside the
entitlement records the last attempt, and a file lock makes the one-hour
minimum spacing hold across processes. The lock is released before any network
request.

A failed attempt leaves the signed entitlement in place and permits another
attempt after one hour. A malformed or future timestamp in the state file is
ignored rather than allowed to suppress renewal indefinitely. Renewal is
best-effort: after the lease expires, paid Studio output stays unavailable
until an attempt succeeds, while the free trial still applies as described
below.

## Local activation and recovery

The **Purchase or recover Studio** link opens the official Studio page with
this machine's Device ID already in the URL:
`https://apexshot.org/studio?device=<device_id>&from=app&platform=<linux|windows>&token_schema=3`.
The page binds the purchase to that ID, so the customer no longer copies and
pastes a Device ID by hand. If the app cannot read a Device ID, the link falls
back to plain `https://apexshot.org/studio`.

After a purchase or recovery, the website opens
`apexshot://studio/activate?token=<unpadded base64url envelope>`. Both desktop
packages register the `apexshot` URL scheme: the Linux desktop entry declares
an `x-scheme-handler`, and the Windows installer registers it under the
per-user `Software\Classes` key. The app receives the link, decodes the token,
and verifies it offline exactly as if it had been pasted, including the
signature, the schema 2 or 3 device binding, and the token size limit. A link
from any other website therefore cannot install a licence that this build
accepts.

Manual activation stays available as the fallback. Open **Settings → Studio**,
paste the signed entitlement, and select **Activate**. In both paths the token
is verified locally and stored at
`${XDG_CONFIG_HOME:-~/.config}/apexshot/studio/entitlement.json` with private
directory/file permissions, an advisory file lock, and atomic replacement. The
renewal state is stored beside it at `renewal-attempt.json`. A malformed or
invalid replacement does not overwrite a previously valid token. The app
reloads and verifies the token from disk when checking access, so activation
survives restart. Offline access follows the token schema and lease rules
above.

The desktop calls only the official lease renewal endpoint. It does not call a
purchase, account, or recovery API; the person providing the token must verify
purchase ownership before issuing one. Purchases, token issuance, and recovery
run in the separate Cloud service, with Polar as the merchant of record; the
desktop repository contains no production signing key or issuance service.

When an export, copy, or upload would use a Studio capability without an
eligible token, the editor raises an in-window card instead of a desktop
notification. On an eligible build, a missing license offers an upgrade link
and inline activation; activating a covered license re-runs the blocked
export. An invalid saved license offers recovery and activation without a
purchase pitch. A build that cannot verify licenses links to the official
Studio availability and recovery page and explains that buying a license alone
cannot enable verification in that build. A token whose update period does not
cover the running build offers license management without a repurchase prompt.

Previewing Studio features and saving/opening editable projects remain free.
Only final clean rendering that actually uses a Studio capability requires an
eligible token. Hidden or inactive zoom clips and unused camera settings do not
trigger the gate. Legacy zoom easing, classic animation, shared rendering
improvements, normal image backgrounds, and default zoom-camera settings stay
free.

## Free trial

Every computer can make three Studio outputs before activation. The count is
stored at
`${XDG_CONFIG_HOME:-~/.config}/apexshot/studio/trial.json` beside the
entitlement, with the same private directory and file permissions and the same
atomic replacement. A missing or unreadable file means nothing has been used,
and the stored count saturates at three so a duplicated or edited file cannot
grant more free outputs.

The trial applies to a refusal that activation or renewal could fix: a missing,
invalid, mismatched, uncovered, or expired licence. A build that cannot verify
licences, or cannot read its storage, never falls back to the trial, because
buying Studio or renewing alone could not end it.

A trial output must finish to count. A cancelled or failed render, copy, or
upload never consumes one, and a build with a covering licence never touches
the counter. While the trial is active, the editors show
`Studio · N free exports left` beside Export and refresh it as the document's
Studio usage changes. After the last free output finishes, the not-activated
upgrade card appears with the title "You've used your 3 free Studio exports".
Successful trial outputs also say how many remain (or that it was the last
one) in the editor's normal completion feedback.

## Refunds and offline limits

The published policy is a 14-day refund window on the first Studio purchase,
stated on the website's refund page and in the checkout terms. Schema 2 and 3
tokens are bound to the claimed device. There is no online revocation list, so
a refund or a removed device cannot be revoked instantly while that machine is
offline. A schema 3 token stops authorizing final Studio output at its signed
lease expiry, and renewal then fails for a licence the service no longer
recognizes.

A 30-day lease does not mean instant offline revocation. It means that after the
signed expiry, paid Studio output needs a successful renewal. Free capture,
editing, project access, previews, and clean exports continue. Do not promise
immediate refund revocation or use a Cloud cancellation to revoke a desktop
entitlement.

### Rollout and legacy limitations

- A desktop build must understand schema 3 before it can use a schema 3 token.
  Older builds treat that schema as invalid, so the service must not issue
  schema 3 to clients that have not been updated.
- Schema 2 tokens have no lease and remain usable offline until the machine
  connects and migrates to schema 3. Schema 1 tokens issued before the
  device-binding cutoff keep their original unbounded offline behaviour. These
  compatibility paths cannot be revoked offline.
- An offline device that is refunded or removed can use a schema 3 token until
  its lease ends. It cannot renew that token afterwards, and a schema 2 token
  cannot migrate once the service refuses it.
- The lease check uses the system clock. A badly wrong clock cannot be fixed by
  the desktop; the renewal state ignores malformed or future timestamps so a
  corrupted state file cannot suppress attempts forever.

For release staging and promotion steps, see [`AUR_PUBLISHING.md`](AUR_PUBLISHING.md).
