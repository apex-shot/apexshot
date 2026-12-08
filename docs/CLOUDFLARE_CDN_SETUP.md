# Cloudflare installer entrypoint and release mirror

One Worker (`apexshot-install`, in `scripts/cloudflare-worker.js`) and one R2
bucket (`apexshot-releases`) serve ApexShot's installers and release files
from Cloudflare's edge instead of GitHub.

```
apexshot.org/install, /update        -> Worker -> R2 "scripts/<file>", else GitHub raw
apexshot.org/install/{ubuntu,arch,fedora}, /update/{…}
                                     -> Worker -> per-distro script, same order
apexshot.org/download/windows        -> Worker -> 302 to dl.apexshot.org/<tag>/ApexShot-<version>-setup.exe,
                                                  else to the GitHub asset
apexshot.org/dl/<tag>/<asset>        -> Worker streams the R2 object (Range pass-through) and
                                        counts Windows installer downloads

dl.apexshot.org/latest               -> R2 object, plain text: the newest mirrored tag
dl.apexshot.org/<tag>/<asset>        -> R2 object: the mirrored release asset
```

Every artifact except the measured door is served by the bucket's **custom
domain**, not through the Worker, so R2's free egress applies and large files
never count against Worker limits. `/dl/` exists to see the request: the
Windows update window fetches the installer there, and the Worker streams it
from R2 while recording a download with the address hashed at the edge.

### Measured downloads

`/dl/<tag>/<asset>` records `download_started` for `-setup.exe` only, with
`script: mirror`, `asset_type: windows_installer`, and a channel of `update`
when the user agent is the app (`ApexShot/<version>`) or `install` when it is
a browser. It also sends the Cloudflare country, ASN and organisation, a user
agent class, and `HMAC-SHA256(DOWNLOAD_DEDUPE_SALT, window + address + user
agent) truncated to 32 hex characters as `dedupe_id`, rotating once a calendar
month. The address itself never leaves the edge. Only a request without
`Range`, or with `bytes=0-` or `bytes=0-0`, is counted. A resumed request and
the update window's ranged pieces are served but not counted again; the window
counts once through its one-byte `bytes=0-0` probe.

## How the mirror stays current

Nothing in CI uploads to R2, and nobody has to clean it up. The Worker has a
cron trigger (every 15 minutes) that:

1. Finds the latest published tag from the `github.com/.../releases/latest`
   redirect. It does not call the GitHub API, whose unauthenticated rate limit
   Cloudflare's shared addresses run out of.
2. Reads the release's `SHA256SUMS` and copies each user-facing asset it lists
   into `<tag>/<name>`: the Windows installer, the `.deb`, the RPMs, the Arch
   package, the GNOME extension zip, and the Studio release metadata, then
   `SHA256SUMS` itself. Source RPMs and debug packages stay on GitHub only.
   Each write carries the asset's hash from `SHA256SUMS`, and R2 rejects it
   unless the bytes match. Assets already present are skipped.
3. Once every asset is in place, moves `latest` to the new tag.
4. Deletes every mirrored release except the new one and the newest older one.

A run that fails part-way leaves `latest` and the previous release untouched,
and the next run continues where it stopped. A new release therefore reaches
the mirror within about 15 minutes of being published; until then every
client falls back to GitHub.

At roughly 350 MB per release, the two kept releases use about 700 MB of the
account's 10 GB free R2 storage, which the `apexshot-cloud` bucket shares.

## Clients

| Client | Behaviour |
|---|---|
| Website "Download for Windows" (`/download/windows`) | Redirects to the mirror's installer, else GitHub's |
| Linux install/update scripts | `download_file` checks the mirror for the same `<tag>/<name>` and uses it when present, else GitHub. `APEXSHOT_MIRROR_URL=` (empty) forces GitHub |
| Windows in-app updater | Splits the installer into ranged pieces fetched over several connections from `apexshot.org/dl/<tag>/<asset>` (counted there) and GitHub at once, and checks the result against GitHub's `SHA256SUMS`; the mirror is left out when the checksum is unavailable, and a server without range support falls back to one stream |

Release discovery (which version is latest) still reads GitHub in every
client, so GitHub remains the source of truth.

## One-time setup (already done)

- R2 bucket `apexshot-releases`, location automatic, Standard storage.
- Custom domain `dl.apexshot.org` connected to the bucket:
  `npx wrangler r2 bucket domain add apexshot-releases --domain dl.apexshot.org --zone-id <apexshot.org zone id> --min-tls 1.2`
- Worker routes and the cron trigger come from `scripts/cloudflare-wrangler.toml`.
- Secret `DOWNLOAD_DEDUPE_SALT`, the key for the hashed unique-download ids:
  `npx wrangler secret put DOWNLOAD_DEDUPE_SALT --config scripts/cloudflare-wrangler.toml`.
  Without it `/dl/` still serves and counts downloads, but `dedupe_day` and
  `dedupe_week` stay null and the unique columns on the admin page read zero.
  Rotating it starts a fresh set of uniques; keep it stable within a week.

## Deploy

From the repository root:

```bash
npx wrangler deploy --config scripts/cloudflare-wrangler.toml
```

## Check

```bash
curl -fsSL https://dl.apexshot.org/latest
curl -fsSI https://apexshot.org/download/windows | grep -iE '^(HTTP|location|x-apexshot-source)'
curl -fsSI https://apexshot.org/dl/v0.4.0/ApexShot-0.4.0-setup.exe | grep -iE '^(HTTP|content-length|x-apexshot-source)'
npx wrangler r2 object get apexshot-releases/latest --pipe --remote
npx wrangler tail apexshot-install          # watch a cron run's "mirrored …" lines
```

`x-apexshot-source: r2` on `/download/windows` means the mirror served it;
`github` means the mirror did not have the release yet.

## Troubleshooting

| Symptom | Cause |
|---|---|
| `latest` never appears | The cron run fails. `wrangler tail apexshot-install --format pretty` shows the error; a release without `SHA256SUMS` stops the run. |
| `/download/windows` says `github` long after a release | Same as above, or the release has no `-setup.exe` asset. |
| `curl https://apexshot.org/install` returns the website | Route not registered. Re-deploy and check Workers → Routes. |
| Site homepage broke | A route pattern is too broad. They must stay `apexshot.org/install*`, `/update*`, the exact `/download/windows`, and `/dl/*`. |
| Unique download columns stay empty | `DOWNLOAD_DEDUPE_SALT` is not set, or the page predates the migration that adds `dedupe_day`/`dedupe_week`. |

## Rollback

Delete the Worker's routes in Workers → Routes; `apexshot.org` reverts to its
origin. Clients that read the mirror fall back to GitHub on their own once
the mirror stops answering, so disconnecting `dl.apexshot.org` is also safe.
