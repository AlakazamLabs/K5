#!/bin/bash
# Runs inside the VM: what an honest job expects of the image.
t() { local n=$1; shift; if o=$("$@" 2>&1); then echo "ok   $n: $(echo "$o" | head -1 | cut -c1-90)"; else echo "FAIL $n: $(echo "$o" | tail -5 | cut -c1-300)"; fi; }
for c in "gcc --version" "g++ --version" "cc --version" "clang --version" "make --version" "cmake --version" "git --version" "python3 --version" "pip3 --version" "node --version" "npm --version" "go version" "rustc --version" "cargo --version" "cargo clippy --version" "bun --version" "uv --version" "curl --version" "wget --version" "jq --version" "sqlite3 --version" "ssh -V" "sudo id" "vi --version" "nc -h" "gdb --version" "iptables -V" "ps --version" "docker --version" "docker compose version" "docker buildx version" "openssl version" "unzip -v" "rsync --version" "strace -V" "locale" "tar --version" "zstd --version"; do t "$c" $c; done
cd /work/src
printf '#include <stdio.h>\n#include <openssl/ssl.h>\nint main(){printf("c %%s\\n", OpenSSL_version(0));}' > a.c; t "compile C with openssl" sh -c 'gcc a.c -o a $(pkg-config --cflags --libs openssl) && ./a'
printf '#include <iostream>\nint main(){std::cout<<"cpp\\n";}' > b.cc; t "compile C++" sh -c 'c++ b.cc -o b && ./b'
t "cargo new + test" sh -c 'cargo new -q --lib r && cd r && cargo test -q 2>&1 | grep "test result" | head -1'
t "go build" sh -c 'mkdir g && cd g && go mod init x >/dev/null 2>&1; printf "package main\nimport \"fmt\"\nfunc main(){fmt.Println(\"go\")}" > main.go && go run .'
t "python venv" sh -c 'python3 -m venv v && v/bin/python -c "import ssl,sqlite3,ctypes,zlib;print(ssl.OPENSSL_VERSION)"'
t "node" node -e 'console.log("js", process.arch)'
t "git commit" sh -c 'mkdir q && cd q && git init -q && git -c user.name=a -c user.email=a@b commit -q --allow-empty -m x && git log --oneline'
t "dpkg audit" sh -c 'x=$(dpkg --audit); [ -z "$x" ] || { echo "$x"; false; }; dpkg -l | wc -l'
t "apt-get check" apt-get check
t "every library is found" sh -c 'm=$(find /usr/bin /usr/sbin /usr/lib/x86_64-linux-gnu /opt/toolchain/node/bin /opt/toolchain/rust/bin -maxdepth 1 -type f \( -perm -100 -o -name "*.so*" \) -exec ldd {} + 2>/dev/null | grep "not found" | sort | uniq -c | head); [ -z "$m" ] || { echo "$m"; false; }; echo all'
t "setuid sudo, shadow owner" stat -c '%a %U:%G %n' /usr/bin/sudo /etc/shadow
t "toolchain is read-only" sh -c '! touch /opt/toolchain/x 2>/dev/null && echo yes'
t "ca bundle" sh -c 'grep -c BEGIN /etc/ssl/certs/ca-certificates.crt'
t "docker info" sh -c 'docker info 2>/dev/null | grep -E "Storage Driver|Cgroup|Server Version" | paste -sd" "'
t "docker run" sh -c 'mkdir d && cd d && printf "package main\nimport \"fmt\"\nfunc main(){fmt.Println(\"in a container\")}" > m.go && CGO_ENABLED=0 go build -o m m.go && printf "FROM scratch\nCOPY m /m\nCMD [\"/m\"]" > Dockerfile && docker build -q -t t . >/dev/null && docker run --rm t'
t "docker bridge + port" sh -c 'cd d && docker run -d --rm --name w -p 8088:80 t >/dev/null 2>&1; docker network create n1 && docker network rm n1'
t "docker is in the job cgroup" sh -c 'cat /proc/$(pgrep -x dockerd)/cgroup'
[ -s /work/docker.log ] && grep -iE "level=(error|fatal)" /work/docker.log | head -5
df -h / /work | tail -2
