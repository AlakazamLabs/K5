# The JS client (client/), as a commands file for tools/job.sh: the part `client` of
# tools/gate-parts.txt. Needs Node 22 and npm's registry (npm ci).
#   client_head      its tests at this commit, typechecked first; vitest counts them, and a run of
#                    none fails
#   client_shipped   the client of the newest release against this commit's server side: its own
#                    tests, with this commit's test/fake-server.ts and the kit's vectors at this commit
#                    (its vector tests read ../../crates/base/tests/vectors). A change on the wire the
#                    shipped client can't take is red here.
# The shipped client comes with the job: .mpc-client-shipped.tgz at the root, the tag's client/
# (`git archive --format=tar.gz -o .mpc-client-shipped.tgz TAG client`). It is unpacked beside
# client/ for the step and removed after it; with no archive the step fails, saying so.
timed client_head sh -c 'cd client && npm ci --silent && npx tsc --noEmit && npx vitest run --maxWorkers=2'
cl_shipped() {
  [ -s .mpc-client-shipped.tgz ] || { echo "client: no .mpc-client-shipped.tgz: the newest release's client/ is sent with the job"; return 1; }
  # beside client/, so its ../../ paths are this commit's, as they are client/'s
  cl_t=$(mktemp -d) && tar -xzf .mpc-client-shipped.tgz -C "$cl_t" && [ -s "$cl_t/client/package.json" ] || { echo "client: the archive holds no client/package.json"; return 1; }
  rm -rf .mpc-client-shipped && mv "$cl_t/client" .mpc-client-shipped && rm -rf "$cl_t" || return 1
  echo "client: the shipped client, $(grep -oE '"version": *"[^"]*"' .mpc-client-shipped/package.json)"
  cp client/test/fake-server.ts .mpc-client-shipped/test/fake-server.ts || return 1
  (cd .mpc-client-shipped && npm ci --silent && npx vitest run --maxWorkers=2); r=$?
  rm -rf .mpc-client-shipped
  return $r
}
timed client_shipped cl_shipped
