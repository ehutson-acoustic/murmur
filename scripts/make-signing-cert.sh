#!/usr/bin/env bash
# Creates a self-signed "Murmur Local Signing" code-signing certificate in the login
# keychain. Signing every build with the same certificate keeps the app's identity
# stable, so macOS remembers its Microphone and Accessibility permissions across
# rebuilds. The certificate does not need to be trusted to sign.
set -euo pipefail
name="Murmur Local Signing"
if security find-identity -p codesigning | grep -q "\"$name\""; then
  echo "\"$name\" already exists."
  exit 0
fi
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cat > "$dir/cert.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $name
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
  -keyout "$dir/key.pem" -out "$dir/cert.pem" -config "$dir/cert.cnf" 2>/dev/null
pw=$(/usr/bin/openssl rand -hex 16)
/usr/bin/openssl pkcs12 -export -inkey "$dir/key.pem" -in "$dir/cert.pem" \
  -name "$name" -out "$dir/id.p12" -passout "pass:$pw"
security import "$dir/id.p12" -k "$HOME/Library/Keychains/login.keychain-db" \
  -P "$pw" -T /usr/bin/codesign
echo "Created \"$name\". Rebuild with scripts/build-app.sh."
