#!/usr/bin/env bash
# mk-templates.sh DIR: the empty disks root copies for each VM (not signed: no
# content): scratch-{s,m,l,xl}.ext4 (20/40/80/160 GiB) and cache.ext4 (20 GiB).
# Scratch is thrown away with its VM, so it has no journal. A cache outlives
# its VM and is kept however the VM ends (a guest crash, a kill at the time
# limit), so it has one: the next mount replays it.
set -euo pipefail; d=$1; mkdir -p "$d"
mk() { rm -f "$d/$1.new"; truncate -s "$2" "$d/$1.new"; mke2fs -q -t ext4 -b 4096 -m 0 $4 -i 32768 -E lazy_itable_init=0,lazy_journal_init=0,nodiscard -L "$3" "$d/$1.new"; chmod 0600 "$d/$1.new"; mv "$d/$1.new" "$d/$1"; }
mk scratch-s.ext4 20G k5-work -O^has_journal; mk scratch-m.ext4 40G k5-work -O^has_journal; mk scratch-l.ext4 80G k5-work -O^has_journal
mk scratch-xl.ext4 160G k5-work -O^has_journal
mk cache.ext4 20G k5-cache -Ohas_journal; ls -las "$d"
