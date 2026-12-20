# Product website

The public site is [pawcommander.capture402.xyz](https://pawcommander.capture402.xyz/). Its source lives in `website/` alongside the application. It is static HTML, CSS, and JavaScript, with no build dependencies, third-party font requests, analytics, wallet connections, or application backend.

The design uses the official [Catppuccin Frappé palette](https://catppuccin.com/palette/). Outfit (headings) and Manrope (body text) are self-hosted Latin WOFF2 fonts from Google Fonts; their SIL Open Font Licenses are included in `website/assets/fonts/`. The supplied application screenshot is preserved as `website/assets/workspace.png`; its rounded corners and surrounding surface are CSS, not edits to the image.

## Preview and edit

```sh
python3 -m http.server 4173 --bind 127.0.0.1 --directory website
```

Open `http://127.0.0.1:4173/`. Edit `index.html`, `sftp/index.html`, `styles.css`, and `script.js`. Check the [SFTP guide](https://pawcommander.capture402.xyz/sftp/) against the [user guide](USER_GUIDE.md#sftp-connections) when changing transfer behavior. Check desktop and mobile layouts, keyboard navigation, roadmap disclosures, and both copy-address buttons. The copy buttons require a secure context (HTTPS or localhost); their fallback selects the address for manual copying.

The cat companion appears at the lower right, with a second invitation in the hero. Clicking or pressing Enter on **Pet me** changes its expression, shows hearts, and updates a polite status message. Pet counts are only in memory for the current page visit. The minus control or Escape minimizes it; the paw button restores it. Check these interactions, focus handling, and reduced-motion behavior when changing the companion. The original community-section cat is a separate decorative illustration.

Keep release links, version, archive size, platform requirements, and first-launch notes aligned with the actual GitHub release. The six roadmap phases are an editorial snapshot of the development plan, not a live integration. Update their descriptions, status, and date after checking the current roadmap; keep planned capabilities separate from released ones. Do not publish internal task notes, account details, or private workspace links.

Donation addresses are literal text in the page. Copy buttons copy that visible text. Update both the address and its network label together, then check the copied value. The page does not initiate transactions.

## Search and link previews

The homepage has one descriptive H1, a page title and description, a self-referencing HTTPS canonical URL, Open Graph and Twitter card metadata, and `WebSite` structured data describing PawCommander as a `SoftwareApplication`. Update `softwareVersion` alongside the visible download version. Include only genuine, visible reviews or ratings if they become available. Keep these aligned with the visible product and currently available download. Content and links are present in the HTML without JavaScript. Structured data does not guarantee a particular search appearance.

`robots.txt` permits crawling and points to `sitemap.xml`. The canonical pages are `/` and `/sftp/`. Keep the sitemap, navigation, deployment archive, HTTPS checks and IndexNow URL list in sync. Do not add section fragments, static assets, outbound redirects, or GitHub pages. Update each page’s `lastmod` on the date of a significant content, link or structured-data change. Add other URLs only when publishing distinct indexable pages. Google ignores sitemap `priority` and `changefreq` values.

After verifying site ownership in Google Search Console, submit `https://pawcommander.capture402.xyz/sitemap.xml` and inspect the homepage URL. Request indexing after significant updates and monitor the reported status; publishing or submitting a sitemap does not establish that Google has indexed the page. See Google's [sitemap guidance](https://developers.google.com/search/docs/crawling-indexing/sitemaps/build-sitemap) and [site-name guidance](https://developers.google.com/search/docs/appearance/site-names).

## Server setup

The production site uses nginx with an independent virtual host. `deploy/pawcommander.nginx.conf` is the HTTPS configuration template. It expects:

- DNS for `pawcommander.capture402.xyz` pointing to the server.
- A Let's Encrypt certificate at `/etc/letsencrypt/live/pawcommander.capture402.xyz/`.
- HTTP-01 validation files served from `/var/www/pawcommander/acme`.
- nginx's existing Certbot TLS options and DH parameter files.
- Certificate auto-renewal with an nginx reload after successful renewal.
- The fixed outbound destination map from `deploy/pawcommander-outbound.conf`, installed in `/etc/nginx/conf.d/pawcommander-outbound.conf` inside nginx's `http` context. The `/go/github/` links preserve server-side click counts without client-side analytics or arbitrary redirect destinations.

For a new server, first serve the ACME location over HTTP, obtain the certificate using the existing Certbot account, then install the HTTPS configuration. Run `nginx -t` before reloading. Do not replace unrelated virtual hosts.

When changing the downloadable release, update both the page and the fixed destination map. Back up the installed map, install the checked version, run `nginx -t`, and reload nginx before publishing the page. Verify each outbound route's `Location`, including both download buttons and release notes. If publication fails, restore the previous map and reload nginx. The normal static deployment script does not install nginx configuration files.

## Publish an update

After checking the diff and preview:

```sh
bash scripts/deploy-website.sh <SSH host or user@host>
```

The script requires SSH access with a verified host key, noninteractive sudo on the destination, and local Node.js for the JavaScript syntax check. It uploads only an explicit list of static assets, verifies the archive checksum, and installs an immutable release under `/var/www/pawcommander/releases/`. It switches the `current` symlink atomically, checks the homepage over HTTPS against the local HTML checksum and compares the served SFTP guide, sitemap, robots file, favicon and verification file with the new release. If a check fails, it restores the previous symlink. No application process or nginx reload is needed for normal content updates.

After the HTTPS checks pass, the server sends the canonical URLs of new or changed HTML pages to [IndexNow](https://www.indexnow.org/documentation). The first deployment uses OpenSSL to generate a random key in `/var/www/pawcommander/indexnow-key`. Each release serves the required verification file at the root. Keep the key and its filename out of Git and deployment logs. A notification failure is reported separately and leaves the verified site online. Check [Bing Webmaster Tools](https://www.bing.com/webmasters/) for crawl and indexing status. Google Search Console handles Google submissions separately.

Previous releases stay available for manual rollback. On the server, create a new symlink to the chosen previous release and atomically rename it to `/var/www/pawcommander/current`. Check the public HTTPS page afterward. Keep deployment credentials and server-specific access notes outside Git.

Before reporting a release as published, check public HTTPS, the HTTP redirect, static assets, download links, roadmap toggles, and the donation buttons. Update the repository's Website field if the domain changes.

## macOS updates and installation statistics

The website's HTTPS virtual host also serves the [signed Apple Silicon appcast](https://pawcommander.capture402.xyz/updates/macos-arm64/appcast.xml) and accepts opt-in reports from the desktop app. The update feed and database live outside the static website releases.

Install `deploy/pawcommander-limits.conf` and `deploy/pawcommander-checks.conf` in `/etc/nginx/conf.d/` and `deploy/pawcommander-services.conf` in `/etc/nginx/snippets/`. The virtual host includes the services snippet. Set up the [update check collector](#update-check-report) before reloading nginx. Install `scripts/usage-metrics.py` in `/opt/pawcommander-metrics/` and `deploy/pawcommander-metrics.service` in `/etc/systemd/system/`. Run `systemctl daemon-reload` and `systemctl enable --now pawcommander-metrics.service`. Verify the service is listening on loopback, run `nginx -t`, then reload nginx.

For each release, verify the published ZIP and the [signed feed](../CONTRIBUTING.md#macos-update-and-statistics-configuration). Stage the XML as a separate file in `/var/www/pawcommander/updates/macos-arm64/` with mode 0644. Back up the current feed outside the web root and atomically rename the staged file to `appcast.xml`. Compare the HTTPS response byte for byte with the signed input and check for updates from an installed copy.

The receiver accepts `POST /metrics/v1/heartbeat` through nginx. Read aggregate counts on the host with

```sh
sudo python3 -I -B /opt/pawcommander-metrics/usage-metrics.py --db /var/lib/pawcommander-metrics/usage.sqlite3 report
```

The report counts distinct participating installations over the last 7 and 30 calendar days and groups the 30-day count by last reported version. The app reports at most once every 24 hours. An upgrade appears in the totals on the next report from that installation.

### Update check report

On the server, run `sudo /usr/local/bin/paw-updates` for the summary, or add either or both options for details.

```sh
sudo /usr/local/bin/paw-updates --daily --by-ip
```

Each period includes today in UTC. “Unique IPs” counts distinct source addresses across all versions. “IPs on 2+ days” counts addresses seen on at least two different dates within the period. Multiple checks on one day count once toward active days. The same address can appear under several versions. Shared networks, VPNs and changing addresses make these estimates approximate. A matching User-Agent can also be imitated. This report is independent of the opt-in installation report.

The nginx rule accepts successful GETs (200 or 304) to the exact appcast path with a PawCommander and Sparkle version in the User-Agent. It uses the direct peer address. Recheck that assumption before adding any proxy or CDN. Nginx sends the address and app version over a private Unix datagram socket. Delivery is best effort so a failed collector does not prevent an update. The collector stores daily counts by HMAC-SHA256 label and version for 30 UTC dates. Keep its key and database private under `/var/lib/pawcommander-checks/`. No report endpoint is served over HTTP.

On Ubuntu with nginx workers in `www-data`, install the collector from the repository root.

```sh
sudo install -m 755 scripts/update-checks.py /usr/local/bin/paw-updates
sudo install -m 644 deploy/pawcommander-checks.service deploy/pawcommander-checks.socket /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now pawcommander-checks.socket pawcommander-checks.service
sudo systemctl is-active pawcommander-checks.socket pawcommander-checks.service
```

Check `nginx -t` before reloading. Verify the signed feed is unchanged and that ordinary browser requests do not increase the count. To disable collection, restore `access_log off;` in the appcast location and reload the validated configuration before disabling the service and socket. Leave the heartbeat location unchanged.
