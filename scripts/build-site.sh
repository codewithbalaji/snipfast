#!/bin/sh
# Copies site/ to _site/ and fills {{VERSION}} with the latest published release.
set -eu
cd "$(dirname "$0")/.."
url=$(curl -fsSIo /dev/null -w '%{redirect_url}' https://github.com/codewithbalaji/snipfast/releases/latest)
V=${url##*/v}
case $V in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) echo "could not read the latest release version (got '$url')" >&2; exit 1 ;;
esac
rm -rf _site && cp -r site _site
grep -rIl '{{VERSION}}' _site | xargs sed -i "s/{{VERSION}}/$V/g"
if grep -rIq '{{' _site; then echo "unfilled placeholder in _site" >&2; exit 1; fi
echo "built _site for v$V"
