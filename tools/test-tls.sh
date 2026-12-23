#!/bin/sh
# Generate a one-use localhost fixture. No Windows/system trust store is modified.
set -eu
dest="${1:-target/test-tls}"
umask 077
mkdir -p "$dest"
cd "$dest"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 -subj '/CN=Leto local tests only' -keyout ca.key -out ca.pem -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign'
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -subj '/CN=localhost' -keyout peer.key -out peer.csr
printf '%s\n' 'subjectAltName=DNS:localhost,DNS:detectportal.firefox.com,DNS:www.cloudflare.com,DNS:chatgpt.com,DNS:app.notion.com,DNS:speed.cloudflare.com' 'basicConstraints=critical,CA:FALSE' 'keyUsage=critical,digitalSignature' 'extendedKeyUsage=serverAuth' >peer.ext
openssl x509 -req -in peer.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out peer.pem -days 1 -extfile peer.ext
openssl x509 -in ca.pem -outform DER -out ca.der
openssl x509 -in peer.pem -outform DER -out peer.der
openssl pkcs8 -topk8 -in peer.key -outform DER -out key.der -nocrypt
