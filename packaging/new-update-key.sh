#!/usr/bin/env bash
# Makes the key pair that signs releases. Run it once, on your own computer.
# The public half goes into the repository and into every build from then on;
# the private half becomes the repository secret UPDATE_SIGNING_KEY.
set -euo pipefail
# The private key is readable by its owner only, from the moment it is written.
umask 077
cd "$(dirname "$0")/.."
[ -s packaging/update-key.pub ] && { echo "packaging/update-key.pub already holds a key" >&2; exit 1; }
openssl genpkey -algorithm ed25519 -out update-key.pem
openssl pkey -in update-key.pem -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n' > packaging/update-key.pub
cat <<TEXT
1. Add the contents of update-key.pem as the repository secret UPDATE_SIGNING_KEY
   (GitHub: Settings, Secrets and variables, Actions).
2. Keep a copy of update-key.pem somewhere safe, then delete it from here.
3. Commit packaging/update-key.pub.
TEXT
