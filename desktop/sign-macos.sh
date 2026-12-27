#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

app=${1:-dist/WeClipSync.app}
expected=062383e5b0c6b7be42080d5df0d005ed034d44f7aed97a52402a11e3623db0e4
workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT

if [ "${MACOS_CERTIFICATE_BASE64+x}${MACOS_CERTIFICATE_PASSWORD+x}" ]; then
    : "${MACOS_CERTIFICATE_BASE64:?Missing MACOS_CERTIFICATE_BASE64}"
    : "${MACOS_CERTIFICATE_PASSWORD:?Missing MACOS_CERTIFICATE_PASSWORD}"
    certificate="$workdir/signing.p12"
    password_file="$workdir/password"
    (
        umask 077
        printf '%s' "$MACOS_CERTIFICATE_BASE64" | openssl base64 -d -A > "$certificate"
        printf '%s' "$MACOS_CERTIFICATE_PASSWORD" > "$password_file"
    )
    unset MACOS_CERTIFICATE_BASE64 MACOS_CERTIFICATE_PASSWORD
else
    certificate=$(git config --local --get weclipsync.macosSigningCertificate)
    password_file=$(git config --local --get weclipsync.macosSigningPasswordFile)
    if [ -x target/tools/bin/rcodesign.exe ]; then
        PATH="$PWD/target/tools/bin:$PATH"
    fi
fi

# Check the pinned certificate before signing, then compare it with the embedded signer.
openssl pkcs12 -in "$certificate" -passin stdin -clcerts -nokeys -out "$workdir/leaf.pem" < "$password_file"
openssl x509 -in "$workdir/leaf.pem" -noout -checkend 0
openssl x509 -in "$workdir/leaf.pem" -outform DER -out "$workdir/expected.der"
digest=$(openssl dgst -sha256 "$workdir/expected.der")
if [ "${digest##* }" != "$expected" ]; then
    echo 'Unexpected WeClipSync macOS signing certificate.' >&2
    exit 1
fi

rcodesign sign -C /dev/null --timestamp-url none --p12-file "$certificate" \
    --p12-password-file "$password_file" "$app"
binary="$app/Contents/MacOS/WeClipSync"
rcodesign extract cms-raw "$binary" > "$workdir/signature.der"
openssl pkcs7 -inform DER -in "$workdir/signature.der" -print_certs -out "$workdir/signer.pem"
openssl x509 -in "$workdir/signer.pem" -outform DER -out "$workdir/signer.der"
cmp "$workdir/expected.der" "$workdir/signer.der"
if [ "$(uname -s)" = Darwin ]; then
    codesign --verify --strict "$app"
else
    rcodesign verify "$binary"
    rcodesign extract code-directory-raw "$binary" > "$workdir/directory.bin"
    openssl cms -verify -binary -inform DER -in "$workdir/signature.der" \
        -content "$workdir/directory.bin" -CAfile "$workdir/signer.pem" -purpose any -out /dev/null
fi
