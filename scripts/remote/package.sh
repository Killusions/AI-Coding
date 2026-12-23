#!/usr/bin/env bash
set -euo pipefail
dest=$1
archive=target/oc-web.tgz
integrity='2fhhm+tS4hMTMvq4D9AL9qGvPRTJ4cOO8Zj3zcQSmELK5x1262HK96K6ubRYG6eeCWed0kOxbTEwxPILG/VH2A=='
if [[ ! -f "$archive" ]]; then
    curl -fsSL --retry 3 'https://registry.npmjs.org/@openchamber/web/-/web-2.11.2.tgz' -o "$archive.part"
    mv "$archive.part" "$archive"
fi
[[ $(openssl dgst -sha512 -binary "$archive" | openssl base64 -A) == "$integrity" ]] || exit 1
mkdir -p "$dest"
cp scripts/remote/{package.json,package-lock.json,*.mjs} "$dest/"
npm ci --prefix "$dest" --ignore-scripts --no-fund --no-audit
tar xzf "$archive" -C "$dest" package/package.json \
    package/build/server/lib/{projects/project-id,opencode/compatibility,event-stream/guards,event-stream/protocol,ui-auth/url-auth-tokens}.js \
    package/build/server/lib/relay/{host-client,identity,signing-key,relay-socket,tunnel-host,tunnel-codec,downstream-scheduler,provenance,e2ee}.js \
    package/build/server/lib/{web-package-paths,outbound-proxy,enterprise-mode,permission-auto-accept/modes,shared/guards,shared/object-guards,source-control/url-redaction}.js
node --input-type=module -e "import './$dest/package/build/server/lib/relay/host-client.js'"
