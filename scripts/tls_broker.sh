#!/usr/bin/env bash
# Turn a disposable CUBRID container into a TLS-only broker with a test CA.
#
#   scripts/tls_broker.sh CONTAINER CERT_DIR
#
# Writes CERT_DIR/ca.pem (the `ssl_ca` to use) and installs a server certificate
# for localhost and 127.0.0.1 in the container. It restarts the container and
# leaves BROKER1 (port 33000) accepting TLS clients only. Never run it against a
# database you care about.
set -euo pipefail
container=$1
dir=$2
mkdir -p "$dir"
openssl req -x509 -newkey rsa:2048 -nodes -days 7 -subj "/CN=cubrid test CA" \
  -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign" \
  -keyout "$dir/ca.key" -out "$dir/ca.pem"
openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout "$dir/server.key" -out "$dir/server.csr"
printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' >"$dir/ext"
openssl x509 -req -in "$dir/server.csr" -CA "$dir/ca.pem" -CAkey "$dir/ca.key" -CAcreateserial \
  -days 7 -extfile "$dir/ext" -out "$dir/server.pem"
chmod 644 "$dir/server.key" "$dir/server.pem"

conf=$(docker exec "$container" bash -lc 'echo "$CUBRID/conf"')
docker cp "$dir/server.pem" "$container:$conf/cas_ssl_cert.crt"
docker cp "$dir/server.key" "$container:$conf/cas_ssl_cert.key"
docker exec "$container" bash -lc "sed -i '/\[%BROKER1\]/,\$ s/^SSL\([[:space:]]*\)=OFF/SSL\1=ON/' '$conf/cubrid_broker.conf'"
docker restart "$container" >/dev/null

# Ready when the broker answers the TLS magic with its 4-byte port.
port=$(docker port "$container" 33000/tcp | head -n 1 | sed 's/.*://')
for _ in $(seq 1 60); do
  sleep 2
  if reply=$(exec 3<>"/dev/tcp/127.0.0.1/$port" && printf 'CUBRS\x03\x47\0\0\0' >&3 &&
    timeout 3 head -c 4 <&3 | od -An -tx1 | tr -d ' \n') 2>/dev/null && [[ $reply == 00000000 ]] &&
    docker exec "$container" bash -lc "csql -u dba testdb -c 'SELECT 1'" >/dev/null 2>&1; then
    echo "TLS broker ready on port $port; CA: $dir/ca.pem"
    exit 0
  fi
done
echo "TLS broker did not become ready" >&2
exit 1
