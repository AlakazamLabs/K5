#!/bin/sh
# The N−1 check of store format 6: a store this build used for text
# docs only must open, read, write, revert and rewrite on the previous release, and a store
# holding a grid doc must be refused there with one line. It prints `N-1 OK`.
#
# Two halves, so the build half runs on a build node and the other needs no cargo:
#
#   tools/n1/n1.sh layout <previous tag> <dir>   no cargo: <dir>/old is the previous release's
#                                                kit (`git archive <tag>`, the whole tree: its
#                                                own crates/base and every vendor/ dir its
#                                                manifest names), <dir>/n1 the consumer
#                                                (tools/n1/consumer with the old Cargo.lock)
#   tools/n1/n1.sh node <dir>                    on a build node, from the repo root: writes
#                                                text.redb and grid.redb with this build (the
#                                                ignored IT `n1_producer`) into <dir>/n1, then
#                                                runs the consumer against the old kit
#
# With a compute runner that ships the checkout, lay out inside the checkout (an untracked dir)
# and send it with the job, e.g. from the workspace folder:
#   tools/n1/n1.sh layout v0.9.7.1 n1-run
#   k2 compute run <node> --repo <repo> --dirty --needs rust@stable --cpus 4 --mem 8G \
#     -- sh tools/n1/n1.sh node n1-run
# The job's exit is non-zero if any step fails, and the last line is `N-1 OK` when it passes.
#
# Both ways, for a previous release that reads format 6 too (v0.10.0 and later; v0.10.1):
#
#   tools/n1/n1.sh layout-both <previous tag> <dir>   no cargo: <dir>/prev/kit and
#                                                <dir>/head/kit are the two kits (`git archive`
#                                                of the tag and of HEAD), <dir>/fwd and <dir>/rev
#                                                the consumer (tools/n1/consumer-both) built
#                                                against the previous kit and against HEAD's
#   tools/n1/n1.sh node-both <dir>               on a build node: each kit's `n1_producer`, with
#                                                K2MB_N1_RESTORE (it also reverts its revert, so
#                                                the stores hold provenance rows and a record with
#                                                roots), writes text.redb and grid.redb for the
#                                                other build's consumer, which opens both, blames
#                                                the restored line, reverts the other build's
#                                                record, writes, restores and rewrites; with
#                                                K2MB_N1_AGENTS (after v0.10.2) the producer also
#                                                has an own replica and an agent join, so the
#                                                store holds `client_kinds`: a build that doesn't
#                                                know it reports its rewrite refused (NewerData);
#                                                the consumer then deletes the doc, and HEAD's
#                                                build (`n1_kinds_after_delete`) reads the
#                                                file as the delete left it, opens it, and fails
#                                                if a deleted doc's client_kinds rows remain;
#                                                with K2MB_N1_PERSONS (v0.14.0) it also leaves
#                                                person-device writers (persons-<store>): the
#                                                consumer never hands one out, and this build's
#                                                `n1_persons_after` takes keep.md's back; with
#                                                K2MB_N1_TURNS (after v0.14.0) a.md's change and
#                                                a third doc's (turns.md) carry host-given turns
#                                                (`change_turns`): a build that doesn't know the
#                                                table reports its rewrite refused (NewerData),
#                                                and this build's `n1_turns_after` finds a.md's
#                                                rows gone after its open and reads turns.md's
#                                                turn back; with K2MB_N1_VERBS (after v0.14.0) a
#                                                fourth doc (verbs.md) has a pack verb's change
#                                                (`change_verbs`), refused the same way, and this
#                                                build's `n1_verbs_after` reads its verb back
#                                                (each of these four rows fails when what it looks
#                                                for isn't there at all and the build that wrote
#                                                the store is a version that writes it: that is
#                                                how a loss looks. The plants MPC_N1_PLANT=
#                                                both-without-agents, -persons, -persons-list,
#                                                -turns and -verbs each leave one part out, and
#                                                that part's row fails; for -persons the consumer,
#                                                which reads the list first)
#                                                (its rows run inside the two laid-out kits, so
#                                                each kit carries its name, its version and the
#                                                hash of its files compiled in (`N1_TREE`), and
#                                                each of the four builds (the two kits' rows, the
#                                                two consumers) prints it first: red for a build
#                                                of the wrong tree, and for two kits that are one)
#   tools/n1/n1.sh node-wire <dir>               the live wire's N-1 (wire 3, after v0.14.0), from
#                                                the same dir, node only: the previous client
#                                                reads this kit's goldens, this client the
#                                                previous goldens (client/test/n1-wire.test.ts).
#                                                `N-1 WIRE OK` only when the test runner counts
#                                                every row passed and at least one. With
#                                                MPC_N1_PLANT=wire-without-prev (the previous
#                                                release's files taken away: the rows skip
#                                                themselves) it fails at that count
#
# The version an app opened (after v0.20.0): its pin is slot 3 of a doc's sync rows, which a
# kit that doesn't know it carries:
#
#   tools/n1/n1.sh layout-opened <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/opened the consumer
#                                                (tools/n1/consumer-opened)
#   tools/n1/n1.sh node-opened <dir>             on a build node, from the repo root: this
#                                                build's `n1_opened_producer` pins a blob doc and
#                                                two live docs; the previous release opens both
#                                                kinds, writes one, rewrites the store and
#                                                deletes a doc; this build's `n1_opened_after`
#                                                reads the two pins left and finds the deleted
#                                                doc's gone. The last line is `N-1 OPENED OK`.
#
# A doc's delete by a previous release, against this build's sweep of what it leaves:
#
#   tools/n1/n1.sh layout-deleted <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/deleted the consumer
#                                                (tools/n1/consumer-deleted)
#   tools/n1/n1.sh node-deleted <dir>            on a build node, from the repo root: this build's
#                                                `n1_deleted_producer` writes three docs with a row
#                                                in every per-doc table, as far as the previous
#                                                release opens a store holding them (K2MB_N1_LEVEL:
#                                                format 5, 6 or 8, or 9 for 8 with the native bit);
#                                                the previous release deletes one; this build's
#                                                `n1_deleted_after` finds nothing under its id once
#                                                it has opened the store, and every row of a doc
#                                                whose own row alone was lost. The last line is
#                                                `N-1 DELETED OK`.
#
# The blob references (after v0.10.2), both the case that holds and the documented limit:
#
#   tools/n1/n1.sh layout-refs <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/refs the consumer
#                                                (tools/n1/consumer-refs)
#   tools/n1/n1.sh node-refs <dir>               on a build node, from the repo root: this
#                                                build's `n1_refs_producer` writes a store whose
#                                                docs hold references; the previous release's
#                                                gc keeps those blobs (HELD), collects one named
#                                                only by a value it wrote (LIMIT), refuses a
#                                                rewrite and leaves rows on a delete; this
#                                                build's `n1_refs_after` then opens it: the rows
#                                                and the count go, and a load takes a hold on
#                                                what's still there and reports what isn't.
#                                                The last line is `N-1 REFS OK`.
#
# The carrier (after v0.14.0), both ways:
#
#   tools/n1/n1.sh layout-carrier <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/carrier the consumer
#                                                (tools/n1/consumer-carrier)
#   tools/n1/n1.sh node-carrier <dir>            on a build node, from the repo root: this
#                                                build's `n1_carrier_producer` writes three live
#                                                docs with a carrier each; the previous release
#                                                keeps them past its GC's grace (HELD), writes
#                                                one with its own encode, refuses a rewrite,
#                                                deletes one (row and count left) and writes a
#                                                store of its own; this build's
#                                                `n1_carrier_after` then drops the stale carrier
#                                                and takes the file, reads the untouched one from
#                                                the store, gives back the deleted doc's count,
#                                                and opens the older store with the file as the
#                                                carrier. The last line is `N-1 CARRIER OK`.
#
# The carrier's pairing (after v0.15.1), both ways:
#
#   tools/n1/n1.sh layout-pairing <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/pairing the consumer
#                                                (tools/n1/consumer-pairing)
#   tools/n1/n1.sh node-pairing <dir>            on a build node, from the repo root: this
#                                                build's `n1_pairing_producer` writes three live
#                                                docs of a pack that pairs, each with a carrier
#                                                and its pairing (`carrier_pairings`); the
#                                                previous release (it knows the carrier, not the
#                                                pairing) ignores the pairing rows: it writes one
#                                                doc with its own encode, refuses a rewrite naming
#                                                `carrier_pairings`, deletes one doc (leaving its
#                                                pairing rows) and writes a store of its own;
#                                                this build's `n1_pairing_after` opens the
#                                                untouched doc on its stored pairing, makes the
#                                                written doc's pairing again, finds the deleted
#                                                doc's rows swept after its rewrite, and opens the
#                                                older store with the pairing made from its
#                                                synced state; each with a verb spliced exactly.
#                                                The last line is `N-1 PAIRING OK`.
#
# The structure index's row format 2 (the view items), both ways:
#
#   tools/n1/n1.sh layout-index <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/index-consumer the consumer
#                                                (tools/n1/consumer-index)
#   tools/n1/n1.sh node-index <dir>              on a build node, from the repo root: this
#                                                build's `n1_index_producer` writes <dir>/index
#                                                (a doc whose only row is of format 2, under a
#                                                pack's bumped format, and two of format 1); the
#                                                previous release reads the format-1 rows,
#                                                finds the format-2 doc pending (it never reads
#                                                that row), indexes it under its own format, and
#                                                writes <dir>/prev; this build's
#                                                `n1_index_after` reads both stores, every
#                                                format-1 row with its view items absent, and
#                                                indexes them again. The last line is
#                                                `N-1 INDEX OK`.
#
# An address a purge took from the comments (`@purged`), both ways:
#
#   tools/n1/n1.sh layout-addresses <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/addresses-consumer the
#                                                consumer (tools/n1/consumer-addresses)
#   tools/n1/n1.sh node-addresses <dir>          on a build node, from the repo root: this build's
#                                                `n1_addresses_producer` purges a version whose
#                                                node was named by a person's word, so a comment's
#                                                anchor, a proposed one and the history hold
#                                                `@purged`; the previous release reads all of it as
#                                                an address it doesn't find, replies, moves the
#                                                comment and rewrites the store, and purges such a
#                                                word in a store of its own, which leaves it in the
#                                                comment's address; this build's
#                                                `n1_addresses_after` reads the first store and
#                                                takes the word out of the second. The last line is
#                                                `N-1 ADDRESSES OK`.
#
# The structure index's row format 3 (a container's own record digest, after v0.23.0), both
# ways:
#
#   tools/n1/n1.sh layout-own <previous rev> <dir>  no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/own-consumer the consumer
#                                                (tools/n1/consumer-own)
#   tools/n1/n1.sh node-own <dir>                on a build node, from the repo root: this
#                                                build's `n1_own_producer` writes <dir>/own
#                                                (a.idx, a pack with own records and a bumped
#                                                format, and bad.idx, one that declared own
#                                                records without bumping: both stored under the
#                                                kit's offset format); the previous release
#                                                finds both pending (never Corrupt), indexes
#                                                them under its own format (its commit removes
#                                                the offset rows), and writes <dir>/prev-own (a
#                                                row of format 2); this build's `n1_own_after`
#                                                reads a.idx and bad.idx from those rows with
#                                                the own hashes absent and indexes them again,
#                                                and reads the previous release's row
#                                                unchanged. The last line is `N-1 OWN OK`. With
#                                                MPC_INDEX_MUTANT=own-offset-skipped (the plant:
#                                                rows under the packs' own formats) the
#                                                previous release's side fails on bad.idx,
#                                                naming the Corrupt it read.
#
# The text → tier 0 demotion (`demoted_changes`, after v0.16.0), both ways:
#
#   tools/n1/n1.sh layout-demote <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/demote the consumer
#                                                (tools/n1/consumer-demote)
#   tools/n1/n1.sh node-demote <dir>             on a build node, from the repo root: this
#                                                build's `n1_demote_producer` writes
#                                                <dir>/demote/fwd (two demoted docs, one kept
#                                                both ways); the previous release reads every
#                                                version exactly, is refused a text open
#                                                (PackMismatch), a purge and an erasure
#                                                (NewerData; v0.17.0 and later, which know the
#                                                table, purge and erase, the erasure renaming
#                                                the participant in the live log: K2MB_N1_PREV),
#                                                writes a version and deletes a doc; this
#                                                build's `n1_demote_after` finds the deleted
#                                                doc's live log gone, reads the other's (its
#                                                authors as that release left them) and purges. Then the previous release writes
#                                                <dir>/demote/rev (a text doc with a change the
#                                                file never got and an outside save after), and
#                                                this build's `n1_demote_prev_store` demotes it,
#                                                keeping both. The last line is `N-1 DEMOTE OK`.
#
# Store format 8, the required-features word, both ways:
#
#   tools/n1/n1.sh layout-format <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/format the consumer
#                                                (tools/n1/consumer-format)
#   tools/n1/n1.sh node-format <dir>             on a build node, from the repo root: this
#                                                build's `n1_format_producer` makes three stores
#                                                and stamps them format 8 by hand (the word naming
#                                                chunked, native, and both); the previous release
#                                                checks them by its read range: one that reads up
#                                                to format 7 refuses each at open with one line;
#                                                one that reads format 8 opens the chunked store
#                                                and reads its doc as written (versions and text)
#                                                and refuses native and both; a refused file's
#                                                bytes unchanged, the opened one's format and
#                                                versions kept; then it writes a
#                                                store of its own; this build's `n1_format_after`
#                                                opens that store as before (its format kept, a
#                                                write, a rewrite), opens the chunked one and
#                                                refuses the two that set native. The last line
#                                                is `N-1 FORMAT OK`.
#
# A file type's own verbs on a blob doc (`blob_verbs`, after v0.21.0):
#
#   tools/n1/n1.sh layout-verbs <previous rev> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/verbs the consumer
#                                                (tools/n1/consumer-verbs)
#   tools/n1/n1.sh node-verbs <dir>              on a build node, from the repo root: this
#                                                build's `n1_verbs_producer` writes two blob
#                                                docs, each with a version a verb made, and
#                                                saves the rows' bytes; the previous release
#                                                reads the versions, writes one, rewrites the
#                                                store (a release that knows `blob_verbs`, from
#                                                v0.22.0) or is refused the rewrite naming it
#                                                (NewerData, v0.21.0 and before), and deletes a
#                                                doc; this build's `n1_verbs_after` finds the
#                                                deleted doc's rows gone, holds the live doc's row
#                                                byte for byte to the producer's, after the
#                                                previous release and after its own rewrite, and
#                                                reads the verb back. The last line is
#                                                `N-1 VERBS OK`.
#
# A tier-0 revert's record (`blob_verbs` record version 2, after v0.22.0):
#
#   tools/n1/n1.sh layout-revert <previous rev> <dir>  no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/revert the consumer
#                                                (tools/n1/consumer-revert)
#   tools/n1/n1.sh node-revert <dir>             on a build node, from the repo root: this
#                                                build's `n1_revert_producer` writes a blob doc
#                                                with a verb's version and a revert of it; the
#                                                previous release reads the revert's version
#                                                (from v0.23.0, which knows revert records, as
#                                                `revert`; before, as no verb), writes one and
#                                                rewrites the store;
#                                                this build's `n1_revert_after` reads the
#                                                revert's record back whole. The last line is
#                                                `N-1 REVERT OK`.
#
# A multi-step undo as one change (undo spec v1.15, after v0.24.0): no format change, so the
# previous release must read such a change and revert it like any other:
#
#   tools/n1/n1.sh layout-undo <previous rev> <dir>  no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/undo the consumer
#                                                (tools/n1/consumer-undo)
#   tools/n1/n1.sh node-undo <dir>               on a build node, from the repo root: this
#                                                build's `n1_undo_producer` writes a doc where
#                                                a person's `undo --steps 2` is one change, in
#                                                a store with the history details off (the
#                                                default: no table of the undo steps' windows,
#                                                no feature bit); the previous release reads the
#                                                text it left, finds it one change of kind undo,
#                                                reverts it (both steps back), writes and
#                                                rewrites the store; this build's `n1_undo_after`
#                                                reads what it left. The last line is
#                                                `N-1 UNDO OK`. A second store holds the same undo
#                                                with the history details on: its two steps held
#                                                by their windows' rows (`undo_step_windows`),
#                                                the store stamped with the history details bit
#                                                (bit 4); a third holds a large undo (600 runs
#                                                put back, packed: `provenance_runs`, the packed
#                                                provenance bit, bit 3). A release before v0.29.0
#                                                refuses both at open, naming the bit
#                                                (`MPC-E502`), their bytes unchanged; this build
#                                                reads them back.
#
# The shared writer of a doc at its writers cap (`life/{doc}/shared/..`, which an earlier release
# doesn't know), there and back:
#
#   tools/n1/n1.sh layout-shared <earlier tag> <dir>   no cargo: <dir>/old is the earlier
#                                                release's kit, <dir>/shared the consumer
#                                                (tools/n1/consumer-shared)
#   tools/n1/n1.sh node-shared <dir>             on a build node, from the repo root: this
#                                                build's `n1_shared_producer` writes a doc where
#                                                two people share a writer; the earlier release
#                                                gives it to nobody, blames and edits their text,
#                                                rewrites the store and erases one of them on a
#                                                copy; this build's `n1_shared_after` reads both.
#                                                The last line is `N-1 SHARED OK`.
#
# The person-writer row's retired bit (a retired writer: its row kept, marked never let again),
# which a release before it reads as an unknown row, the other way:
#
#   tools/n1/n1.sh layout-retired <previous tag> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/retired the consumer
#                                                (tools/n1/consumer-retired)
#   tools/n1/n1.sh node-retired-prev <dir>       on a build node, from the repo root: the
#                                                previous release writes prev.redb (ada's free
#                                                writer on laptop, a parked one on her phone) and
#                                                lists its rows; this build's
#                                                `n1_retired_prev_rows` reads each row field for
#                                                field, unchanged, and lets the free writer
#                                                again. The last line is `N-1 RETIRED PREV OK`.
#
# A file type's verb log (`blob_verb_logs`, a per-doc table v0.28.0 was the first to know; no
# native engine):
#
#   tools/n1/n1.sh layout-verb-log <previous rev> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/vlog the consumer
#                                                (tools/n1/consumer-verb-log)
#   tools/n1/n1.sh node-verb-log <dir>           on a build node, from the repo root: this
#                                                build's `n1_verb_log_producer` (tests/
#                                                tier0_verbs.rs) writes <dir>/vl (a blob doc
#                                                where three agents' verbs each made a version
#                                                and recorded its verb log, a person's version
#                                                on top); the previous release opens the store,
#                                                reads the doc and writes a version. A release
#                                                before v0.28.0 is refused a purge of a logged
#                                                version, an erasure of its agent and a rewrite
#                                                of the store (MPC-E502, naming the table) with
#                                                the store file's bytes unchanged by each
#                                                refusal. v0.28.0 and later read each log as
#                                                this build recorded it, keep them all through a
#                                                rewrite, and remove a log with a purge of its
#                                                version and with an erasure of its agent, the
#                                                third left as it was (from v0.29.0, after the
#                                                purge the logs left read as this build's do:
#                                                v0.29.0 verb_logs.rs:227-241). This build's
#                                                `n1_verb_log_after` reads what is left back as
#                                                recorded, and the previous release's version,
#                                                and purges each logged version with its log.
#                                                Then the other way, for v0.28.0 and later: the
#                                                previous release writes <dir>/vl-prev with three
#                                                logs it records itself (its own small file type,
#                                                one verb), and this build's
#                                                `n1_verb_log_prev_store` opens it as an update
#                                                does: each log read as recorded, kept by a
#                                                rewrite, gone with a purge and with an erasure.
#                                                The last line is `N-1 VERB LOG OK`. Plants
#                                                (MPC_N1_PLANT, the previous release's layout
#                                                copy), one for each kind of release and refused
#                                                for the other: prev-knows-verb-log-table (it
#                                                takes the table for one it knows, so its purge
#                                                runs: the consumer fails at the purge's
#                                                refusal); prev-rewrite-loses-a-verb-log (its
#                                                rewrite leaves the first log out: the consumer
#                                                fails at the logs after the rewrite).
#
# The two paths on which a previous release commits `rewrite_pending` before it rewrites the store
# file (tests/n1_open_paths.rs, tools/n1/consumer-open-paths), so that a rewrite it fails holds
# the store shut to it: its open-time sweep (a verb log whose version is gone is removed, the mark
# set, and the same open rewrites the file; a failed rewrite fails the open, and every open after
# it) and its blob purge (the purge commits the mark, then rewrites the file):
#
#   tools/n1/n1.sh layout-open-sweep <previous rev> <dir>   no cargo: <dir>/old is the previous
#   tools/n1/n1.sh layout-blob-purge <previous rev> <dir>   release's kit, <dir>/open-paths the
#                                                consumer (tools/n1/consumer-open-paths)
#   tools/n1/n1.sh node-open-sweep <dir>         on a build node, from the repo root, a store a
#   tools/n1/n1.sh node-blob-purge <dir>         variant in <dir>/stores/<variant>: this build's
#                                                `n1_open_paths_producer` writes every kind of
#                                                data this release stores (a live doc's named
#                                                versions by two people, an undo and its redo,
#                                                an any-file doc's named version and a comment
#                                                thread, a doc set aside after damage, a verb
#                                                log); for open-sweep the logged version's row
#                                                is then removed, as a kit before the verb log's
#                                                table removes it. Variant `off` (what this build
#                                                writes by default): the previous release opens
#                                                the store, sweeps the log and rewrites the file
#                                                (a new file, no byte of the log), or purges an
#                                                any-file version and rewrites the file; it reads
#                                                every doc, edits one and opens the store again.
#                                                Variant `on` (the stored-history switch on: the
#                                                producer's `stored_history_switch` hook) and,
#                                                for open-sweep, `packed` (a large undo's packed
#                                                runs): it refuses the store at open by the
#                                                required feature (`MPC-E502`), its bytes
#                                                unchanged. From v0.29.0, which knows both bits,
#                                                every variant opens as `off` does. This build's
#                                                `n1_open_paths_after`
#                                                then reads every doc, the doc set aside still
#                                                listed. Each variant runs whatever the one
#                                                before it did; the mode is red when one is. The
#                                                last line is `N-1 OPEN SWEEP OK` or
#                                                `N-1 BLOB PURGE OK`. From v0.28.0 (the verb
#                                                log's table, and the consumer's calls).
#
#
# Grouped commits (`CommitDurability::Grouped`, after v0.22.0), both ways:
#
#   tools/n1/n1.sh layout-grouped <previous rev> <dir>   no cargo: <dir>/old is the previous
#                                                release's kit, <dir>/head this checkout's
#                                                (`git archive HEAD`), <dir>/grouped the consumer
#                                                built against the old one
#                                                (tools/n1/consumer-grouped) and
#                                                <dir>/grouped-head this build's side
#                                                (tools/n1/consumer-grouped-head)
#   tools/n1/n1.sh node-grouped <dir>            on a build node, from the repo root, stores in
#                                                <dir>/stores: this build writes clean.redb
#                                                grouped and closes it cleanly (its floor rows
#                                                kept), and stamped.redb, left without a clean
#                                                close after a change waited for its group, then
#                                                opened again (the recovery stamps the seq floor
#                                                bit); the previous release opens clean.redb,
#                                                reads it and edits it; a release before v0.23.0
#                                                refuses stamped.redb at open (`MPC-E502`
#                                                `store_newer`, exit 6, one line, its bytes
#                                                unchanged), and v0.23.0 or later (which keeps
#                                                the seq floor) opens it, finds its lost ranges
#                                                and gives its edits versions past them, never
#                                                one inside; it then writes and edits prev.redb;
#                                                this build reads that edit in clean.redb, opens
#                                                prev.redb grouped, reads and edits it, and opens
#                                                stamped.redb (with the previous release's edits,
#                                                where it made them). Each check
#                                                prints an `N1-GROUPED` line; the last line is
#                                                `N-1 GROUPED OK`.
#
# The rows depend on the previous release: the node modes read each kit's crate version from
# its manifest and hand it to the rows (K2MB_N1_READER, the build whose consumer ran on a store;
# K2MB_N1_PREV, the previous release). Against a release that doesn't know a table (v0.14.0 and
# the turn, verb and carrier tables), they assert what that build does with rows it can't read
# (a rewrite refused, rows and counts its delete leaves); against one that knows them (v0.15.0
# and later), plain round trips (its rewrite and delete take them as this build's do).
# Each table's first release: doc_blob_refs and client_kinds v0.11.0; change_turns, blob_turns,
# change_verbs and the carrier tables v0.15.0; carrier_pairings and demoted_changes v0.17.0.
# Format 6 is read from v0.10.0. Every consumer asserts one outcome for its version, never
# "either".
#
# The previous release's tree is `git archive <tag>` of this repo, or, with
# N1_PREV_ARCHIVE=<file> (a gzipped `git archive` of the tag, made where the tag is: a job's
# checkout has no tags off its history), that file unpacked; `HEAD` is always this checkout's.
#
# A previous release older than v0.10.1 has no K2MB_N1_RESTORE: `node-both` adds the
# revert of the revert to its copy of the producer (mpc-tools edit replace-once), and stops if
# it can't. Ship the
# laid-out dir with the job (an untracked dir in the checkout: `--dirty`). The job prints
# `N-1 OK` once per direction, then `N-1 BOTH OK`.
set -eu
# kit_version DIR: the crate version in DIR/crates/base/Cargo.toml (the kit's own manifest)
kit_version() { sed -n 's/^version = "\(.*\)"$/\1/p' "$1/crates/base/Cargo.toml" | head -1; }
# ver_ge A B: A is version B or later (dotted numbers, compared field by field)
ver_ge() {
  awk -v a="$1" -v b="$2" 'BEGIN { na = split(a, x, "."); nb = split(b, y, "."); n = na > nb ? na : nb
    for (i = 1; i <= n; i++) { p = x[i] + 0; q = y[i] + 0; if (p > q) exit 0; if (p < q) exit 1 }; exit 0 }'
}
# 1 when the previous release laid out in DIR/old is version V or later, else 0
prev_has() { if ver_ge "$(kit_version "$1/old")" "$2"; then echo 1; else echo 0; fi; }
# row VAR=VALUE... cargo test ... NAME -- ...: one of this repo's rows, its output shown, that must
# have RUN: the test runner exits 0 for a name it doesn't find ("0 passed"), so a row renamed, or
# left out of a build, would leave its mode printing OK with nothing checked
row() {
  row_log=$(mktemp); row_rc=0
  env "$@" > "$row_log" 2>&1 || row_rc=$?
  cat "$row_log"
  row_n=$(sed -n 's/^test result: ok\. \([0-9]*\) passed; 0 failed; 0 ignored;.*/\1/p' "$row_log" | awk '{ n += $1 } END { print n + 0 }')
  rm -f "$row_log"
  [ "$row_rc" = 0 ] || return "$row_rc"
  [ "$row_n" = 1 ] || { echo "n1.sh: NOTHING CHECKED: $row_n rows ran, want 1: $*" >&2; return 1; }
}
# program cargo run ...: a program of a mode, its output shown, that must say what it looked at: one
# line `N1-CHECKED opened=<docs it opened> read=<docs it read and held to what they must be>`,
# counted where it does so, neither of them zero. Its own failure is the mode's; the line is for a
# program that ends well with nothing looked at, as no row stands behind it. PROGRAMS, OPENED and
# READ add up, for the mode to say (`programs_say`)
PROGRAMS=0; OPENED=0; READ=0
program() { # DIR VAR=VALUE... cargo run ...
  pr_dir=$1; shift; pr_log=$(mktemp); pr_rc=0
  (cd "$pr_dir" && env "$@") > "$pr_log" 2>&1 || pr_rc=$?
  cat "$pr_log"
  pr_o=$(sed -n 's/^N1-CHECKED opened=\([0-9]*\) read=[0-9]*$/\1/p' "$pr_log" | tail -1)
  pr_r=$(sed -n 's/^N1-CHECKED opened=[0-9]* read=\([0-9]*\)$/\1/p' "$pr_log" | tail -1)
  rm -f "$pr_log"
  [ "$pr_rc" = 0 ] || return "$pr_rc"
  [ "${pr_o:-0}" -gt 0 ] && [ "${pr_r:-0}" -gt 0 ] \
    || { echo "n1.sh: NOTHING CHECKED: ${pr_o:-no count} docs opened, ${pr_r:-no count} read, want both: $*" >&2; return 1; }
  PROGRAMS=$((PROGRAMS + 1)); OPENED=$((OPENED + pr_o)); READ=$((READ + pr_r))
}
programs_say() { echo "n1.sh: $1: $PROGRAMS programs ran, $OPENED docs opened, $READ read back as they must be"; }
# client_rows FILE: the client's test runner wrote its counts (its json report) to FILE: every row
# passed, and there was one. It exits 0 for a file whose rows were all skipped, as the wire's are
# when the previous release's files aren't there
client_rows() {
  row_count() { sed -n "s/.*\"$1\":\([0-9][0-9]*\).*/\1/p" "$2" 2>/dev/null | head -1; }
  t=$(row_count numTotalTests "$1"); p=$(row_count numPassedTests "$1")
  echo "n1.sh: the client's rows: ${p:-no count} passed of ${t:-no count}, $(row_count numPendingTests "$1") skipped, $(row_count numFailedTests "$1") failed"
  [ "${p:-0}" -gt 0 ] && [ "$p" = "$t" ] \
    || { echo "n1.sh: NOTHING CHECKED: want every client row passed, and at least one" >&2; return 1; }
}
# tree_of ROOT REV DEST: the tree of REV in DEST (`git archive`; for a REV other than HEAD,
# N1_PREV_ARCHIVE's file when it is set)
# Its files are dated now: an archive's carry their commit's date, so a tree laid out again where
# another was built (another revision, or a plant's copy) would look older than that build, and
# cargo would run it again instead of this one.
tree_of() {
  if [ "$2" != HEAD ] && [ -n "${N1_PREV_ARCHIVE:-}" ]; then
    tar -xzf "$N1_PREV_ARCHIVE" -C "$3"
  else
    git -C "$1" archive "$2" | tar -x -C "$3"
  fi
  find "$3" -type f -exec touch {} +
}
# mark_tree KIT LABEL: the laid-out kit carries its own name, compiled in: LABEL, its version and
# the sha-256 of every file it was laid out with. A row of its own prints it (`n1_tree`), and so
# does whatever is built against it (`k2_mpc_base::N1_TREE`): the layout copy only
mark_tree() {
  if command -v sha256sum >/dev/null 2>&1; then mt_sum=sha256sum; else mt_sum='shasum -a 256'; fi
  mt_h=$(cd "$1" && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 $mt_sum | $mt_sum | cut -c1-64)
  printf '%s, version %s, files %s' "$2" "$(kit_version "$1")" "$mt_h" > "$1/crates/base/N1_TREE"
  printf '\n/// The tree this kit was laid out from (tools/n1/n1.sh).\n#[doc(hidden)]\npub const N1_TREE: &str = include_str!("../N1_TREE");\n' >> "$1/crates/base/src/lib.rs"
  printf '\n#[test]\n#[ignore = "N-1: tools/n1/n1.sh node-both"]\nfn n1_tree() {\n    println!("\\nN-1 TREE {}", k2_mpc_base::N1_TREE);\n}\n' >> "$1/crates/base/tests/grid_store.rs"
}
# is_tree WHAT DIR KIT COMMAND...: COMMAND, run in DIR, prints the name KIT was laid out with
is_tree() {
  it_what=$1; it_dir=$2; it_want=$(cat "$3/crates/base/N1_TREE"); shift 3
  it_got=$(cd "$it_dir" && "$@" 2>&1 | sed -n 's/.*N-1 TREE //p')
  echo "N-1 TREE $it_what runs: ${it_got:-no name}"
  [ "$it_got" = "$it_want" ] || { echo "n1.sh: THE WRONG TREE: $it_what should be: $it_want" >&2; return 1; }
}
# Every tree this script builds has a target of its own, inside the laid-out dir (so a layout made
# again starts with none), whatever CARGO_TARGET_DIR says. Cargo names a build by its package's
# version and its path from the workspace's root, not by where the tree is: in a shared target (a
# node's warm one) the kit under test, the previous release and any other checkout of the same
# version are one build to it, and the files' dates decide which is run. `cargo` is a shim for the
# length of a node mode. N1_THIS_TARGET: a target for this checkout's own rows that outlives the
# mode, for a job that runs several at one commit; nothing else may build in it.
own_targets() {
  N1_CARGO=$(command -v cargo) || { echo "n1.sh: no cargo" >&2; exit 1; }
  N1_TARGETS=$(cd "$1" && pwd)/targets; N1_THIS=$(cd "$(dirname "$0")/../.." && pwd)
  N1_THIS_TARGET=${N1_THIS_TARGET:-$N1_TARGETS/this}
  export N1_CARGO N1_TARGETS N1_THIS N1_THIS_TARGET
  mkdir -p "$N1_TARGETS/bin"
  cat > "$N1_TARGETS/bin/cargo" <<'SHIM'
#!/bin/sh
d=$(pwd -P); while [ "$d" != / ] && [ ! -e "$d/Cargo.lock" ]; do d=$(dirname "$d"); done
if [ "$d" = "$(cd "$N1_THIS" && pwd -P)" ]; then CARGO_TARGET_DIR=$N1_THIS_TARGET
else CARGO_TARGET_DIR=$N1_TARGETS/$(printf '%s' "$d" | cksum | tr ' ' -); fi
export CARGO_TARGET_DIR
exec "$N1_CARGO" "$@"
SHIM
  chmod +x "$N1_TARGETS/bin/cargo"
  PATH=$N1_TARGETS/bin:$PATH; export PATH
}
# open_paths WHAT DIR: node-open-sweep (WHAT open-sweep) and node-blob-purge (blob-purge), each
# variant in a store of its own; every variant runs, and the mode is red when any one is
open_paths() {
  op_what=$1; op_out=$(cd "$2" && pwd); op_prev=$(kit_version "$op_out/old")
  op_name=$(echo "$op_what" | tr 'a-z-' 'A-Z ')
  if ! ver_ge "$op_prev" 0.28.0; then
    echo "N-1 $op_name NOT-APPLICABLE: against $op_prev, a release before the verb log's table (v0.28.0), whose calls the consumer makes"
    exit 3
  fi
  case $op_what in open-sweep) op_vars="off on packed" ;; *) op_vars="off on" ;; esac
  # v0.29.0 knows the history details bit (16) and the packed provenance one (8): it opens the
  # `on` and `packed` stores as `off`'s (v0.29.0: features.rs:64, :72, FEATURES_KNOWN :75); the
  # producer writes what to expect
  op_029=$(prev_has "$op_out" 0.29.0)
  op_red=""
  for op_v in $op_vars; do
    op_d=$op_out/stores/$op_v; rm -rf "$op_d"; mkdir -p "$op_d"
    echo "== $op_what, variant $op_v: this build writes the store"
    if ! row N1_PREV_029=$op_029 K2MB_N1_OUT="$op_d" K2MB_N1_OPEN_PATH="$op_what" K2MB_N1_SWITCH="$op_v" \
      cargo test -p k2-mpc-base --test n1_open_paths n1_open_paths_producer -- --ignored --exact --nocapture; then
      op_red="$op_red $op_v:producer"; continue
    fi
    echo "== $op_what, variant $op_v: the previous release ($op_prev)"
    if ! (cd "$op_out/open-paths" && cargo run -q -- "$op_d" "$op_what" "$op_v") > "$op_d/prev.txt" 2>&1; then
      cat "$op_d/prev.txt"; op_red="$op_red $op_v:previous-release"; continue
    fi
    cat "$op_d/prev.txt"
    # what it says it checked: a store opened twice and docs read, or a refusal
    op_n=$(sed -n 's/^N1-CHECKED opened=\([0-9]*\) read=\([0-9]*\) refused=\([0-9]*\)$/\1 \2 \3/p' "$op_d/prev.txt" | tail -1)
    case $(cat "$op_d/expect.txt"),$op_n in
      open,[1-9]*\ [1-9]*\ 0 | refuse\ *,0\ 0\ [1-9]*) ;;
      *) echo "n1.sh: NOTHING CHECKED: the previous release says '${op_n:-nothing}' for '$(cat "$op_d/expect.txt")'" >&2
         op_red="$op_red $op_v:unchecked"; continue ;;
    esac
    echo "== $op_what, variant $op_v: this build again"
    row K2MB_N1_OUT="$op_d" K2MB_N1_OPEN_PATH="$op_what" K2MB_N1_SWITCH="$op_v" \
      cargo test -p k2-mpc-base --test n1_open_paths n1_open_paths_after -- --ignored --exact --nocapture \
      || op_red="$op_red $op_v:after"
  done
  [ -z "$op_red" ] || { echo "n1.sh: N-1 $op_name RED:$op_red" >&2; exit 1; }
  echo "N-1 $op_name OK"
}
MODE=${1:?layout <tag> <dir> | node <dir> | layout-both <tag> <dir> | node-both <dir> | node-wire <dir> | layout-refs <tag> <dir> | node-refs <dir> | layout-carrier <tag> <dir> | node-carrier <dir> | layout-pairing <tag> <dir> | node-pairing <dir> | layout-index <tag> <dir> | node-index <dir> | layout-own <rev> <dir> | node-own <dir> | layout-demote <tag> <dir> | node-demote <dir> | layout-format <tag> <dir> | node-format <dir> | layout-opened <tag> <dir> | node-opened <dir> | layout-deleted <tag> <dir> | node-deleted <dir> | layout-verbs <rev> <dir> | node-verbs <dir> | layout-revert <rev> <dir> | node-revert <dir> | layout-undo <rev> <dir> | node-undo <dir> | layout-waiting <rev> <dir> | node-waiting <dir> | layout-grouped <rev> <dir> | node-grouped <dir> | layout-shared <tag> <dir> | node-shared <dir> | layout-retired <tag> <dir> | node-retired-prev <dir> | node-retired <dir> | layout-aside <tag> <dir> | node-aside <dir> | layout-open-sweep <rev> <dir> | node-open-sweep <dir> | layout-blob-purge <rev> <dir> | node-blob-purge <dir>}
case $MODE in node | node-*) own_targets "${2:?dir}" ;; esac
case $MODE in
  layout)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/n1"
    # the whole tree: cargo resolves every path dependency, optional ones too (the vendored
    # engine crates since the native engine's seam), so a list of dirs would miss the next one
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer/." "$OUT/n1/"
    cp "$OUT/old/Cargo.lock" "$OUT/n1/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== producer (this build)"
    row K2MB_N1_OUT="$OUT/n1" cargo test -p k2-mpc-base --test grid_store n1_producer -- --ignored
    ls -l "$OUT/n1/text.redb" "$OUT/n1/grid.redb"
    # v0.10.0 and later read format 6, so the grid store opens there
    PREV=$(kit_version "$OUT/old")
    echo "== consumer (the previous release, $PREV)"
    program "$OUT/n1" K2MB_N1_PREV="$PREV" cargo run -q
    programs_say NODE
    echo "N-1 OK"
    ;;
  layout-both)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/prev/kit" "$OUT/head/kit"
    for side in prev head; do
      REV=$TAG; [ "$side" = head ] && REV=HEAD
      # the whole tree (as `layout`): every path dependency the kit's manifest names, optional
      # ones too, whatever the release
      tree_of "$ROOT" "$REV" "$OUT/$side/kit"
      mark_tree "$OUT/$side/kit" "$side = $REV"
      sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/$side/kit/Cargo.toml"
      rm "$OUT/$side/kit/Cargo.toml.bak"
    done
    for pair in "fwd prev" "rev head"; do
      set -- $pair
      mkdir -p "$OUT/$1"
      cp -R "$ROOT/tools/n1/consumer-both/." "$OUT/$1/"
      sed -i.bak "s|\.\./kit/crates/base|../$2/kit/crates/base|" "$OUT/$1/Cargo.toml"
      rm "$OUT/$1/Cargo.toml.bak"
      cp "$OUT/$2/kit/Cargo.lock" "$OUT/$1/Cargo.lock"
      mkdir -p "$OUT/$1/examples"
      printf '//! The kit this consumer is built against, by the name it was laid out with.\nfn main() {\n    println!("N-1 TREE {}", k2_mpc_base::N1_TREE);\n}\n' > "$OUT/$1/examples/n1_tree.rs"
    done
    echo "laid out: $OUT (prev = $TAG, head = HEAD)"
    ;;
  node-both)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    # the two kits are the two trees, and not one: each says its own name, from its rows' build and
    # from the build of the consumer on it
    if cmp -s "$OUT/prev/kit/crates/base/N1_TREE" "$OUT/head/kit/crates/base/N1_TREE" \
      || [ "$(sed 's/.*files //' "$OUT/prev/kit/crates/base/N1_TREE")" = "$(sed 's/.*files //' "$OUT/head/kit/crates/base/N1_TREE")" ]; then
      echo "n1.sh: ONE TREE: the previous release and this build are the same files" >&2; exit 1
    fi
    echo "N-1 BOTH versions: the previous release $(kit_version "$OUT/prev/kit"), this build $(kit_version "$OUT/head/kit")"
    T='cargo test -p k2-mpc-base --test grid_store n1_tree -- --ignored --exact --nocapture'
    is_tree "the previous release's rows" "$OUT/prev/kit" "$OUT/prev/kit" $T
    is_tree "this build's rows" "$OUT/head/kit" "$OUT/head/kit" $T
    is_tree "the consumer of the previous release" "$OUT/fwd" "$OUT/prev/kit" cargo run -q --example n1_tree
    is_tree "the consumer of this build" "$OUT/rev" "$OUT/head/kit" cargo run -q --example n1_tree
    # a previous release older than v0.10.1: its producer gets the revert of its revert here,
    # on the node (the layout copy only; `mpc-tools edit replace-once` refuses unless the
    # revert it follows is there exactly once)
    P="$OUT/prev/kit/crates/base/tests/grid_store.rs"
    if ! grep -q K2MB_N1_RESTORE "$P"; then
      KIT=$(cd "$(dirname "$0")/../.." && pwd)
      A=$(printf '%s\n' '        s.revert(c, 2, false).unwrap();' '        if grid {')
      B=$(printf '%s\n' '        s.revert(c, 2, false).unwrap();' \
        '        if std::env::var("K2MB_N1_RESTORE").is_ok() {' \
        '            let last = s.read(c).unwrap().version;' \
        '            s.revert(c, last, false).unwrap();' \
        '        }' \
        '        if grid {')
      sh "$KIT/tools/mpc-tools.sh" edit replace-once "$P" "$A" "$B" \
        || { echo "n1.sh: the previous release's n1_producer has no revert to add the restore after" >&2; exit 1; }
      echo "added K2MB_N1_RESTORE to the previous release's n1_producer (layout copy only)"
    fi
    # what each producer leaves for the other build. A plant has it leave one part out: the store
    # then looks as it would had the other build lost that part, and the rows have to say so
    LEAVES="K2MB_N1_RESTORE=1 K2MB_N1_AGENTS=1 K2MB_N1_PERSONS=1 K2MB_N1_TURNS=1 K2MB_N1_VERBS=1"
    case ${MPC_N1_PLANT:-} in
      ''|both-without-persons-list) echo "plant: ${MPC_N1_PLANT:-none}" ;;
      both-without-agents|both-without-persons|both-without-turns|both-without-verbs)
        PART=$(printf '%s' "${MPC_N1_PLANT#both-without-}" | tr a-z A-Z)
        LEAVES=$(printf '%s' "$LEAVES" | sed "s/ K2MB_N1_$PART=1//")
        echo "plant: $MPC_N1_PLANT (the producers run with $LEAVES)" ;;
      *) echo "n1.sh: unknown MPC_N1_PLANT $MPC_N1_PLANT" >&2; exit 2 ;;
    esac
    for pair in "fwd head prev" "rev prev head"; do
      set -- $pair
      READER=$(kit_version "$OUT/$3/kit")
      WRITER=$(kit_version "$OUT/$2/kit")
      echo "== $1: the $2 build ($WRITER) writes, the $3 build ($READER) reads"
      # shellcheck disable=SC2086 # LEAVES is words
      (cd "$OUT/$2/kit" && row K2MB_N1_OUT="$OUT/$1" $LEAVES \
        cargo test -p k2-mpc-base --test grid_store n1_producer -- --ignored --nocapture)
      ls -l "$OUT/$1/text.redb" "$OUT/$1/grid.redb"
      (cd "$OUT/$1" && K2MB_N1_WRITER="$WRITER" K2MB_N1_READER="$READER" cargo run -q)
      [ "${MPC_N1_PLANT:-}" != both-without-persons-list ] || rm "$OUT/$1/persons-text.redb" "$OUT/$1/persons-grid.redb"
      # after v0.14.0: a.md's turns (deleted by the other build) swept, turns.md's read back.
      # First: it reads the file as the other build left it, before any open here sweeps it
      (cd "$OUT/head/kit" && row K2MB_N1_OUT="$OUT/$1" K2MB_N1_WRITER="$WRITER" K2MB_N1_READER="$READER" \
        cargo test -p k2-mpc-base --test grid_store n1_turns_after -- --ignored --nocapture)
      # after v0.14.0: verbs.md's pack verb read back after the other build
      (cd "$OUT/head/kit" && row K2MB_N1_OUT="$OUT/$1" K2MB_N1_WRITER="$WRITER" \
        cargo test -p k2-mpc-base --test grid_store n1_verbs_after -- --ignored --nocapture)
      (cd "$OUT/head/kit" && row K2MB_N1_OUT="$OUT/$1" K2MB_N1_WRITER="$WRITER" \
        cargo test -p k2-mpc-base --test grid_store n1_kinds_after_delete -- --ignored --nocapture)
      # v0.14.0: keep.md's person-device writers, taken back by this build after the other's
      (cd "$OUT/head/kit" && row K2MB_N1_OUT="$OUT/$1" K2MB_N1_WRITER="$WRITER" \
        cargo test -p k2-mpc-base --test grid_store n1_persons_after -- --ignored --nocapture)
    done
    echo "N-1 BOTH OK"
    ;;
  node-wire)
    # The live wire's N-1, both ways (client/WIRE.md, "Wire versions"; after v0.14.0, wire 3),
    # from `layout-both`'s dir (no cargo: node only): the previous release's client code and
    # goldens go to client/test/n1-prev/, where client/test/n1-wire.test.ts finds them, and the
    # previous client reads this kit's goldens while this client reads the previous ones.
    # It prints `N-1 WIRE OK`.
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$ROOT/client/test/n1-prev"
    mkdir -p "$ROOT/client/test/n1-prev"
    cp -R "$OUT/prev/kit/client/src" "$ROOT/client/test/n1-prev/src"
    cp -R "$OUT/prev/kit/client/test/golden" "$ROOT/client/test/n1-prev/golden"
    case ${MPC_N1_PLANT:-} in
      '') echo "plant: none" ;;
      wire-without-prev)
        # the previous release's files gone again: the rows skip themselves, and the runner
        # exits 0
        rm -rf "$ROOT/client/test/n1-prev"
        echo "plant: wire-without-prev (no previous client to read with)" ;;
      *) echo "n1.sh: unknown MPC_N1_PLANT $MPC_N1_PLANT" >&2; exit 2 ;;
    esac
    J=$(mktemp)
    (cd "$ROOT/client" && npm ci --no-audit --no-fund \
      && npx vitest run test/n1-wire.test.ts --reporter=default --reporter=json --outputFile.json="$J")
    client_rows "$J"
    rm -f "$J"
    echo "N-1 WIRE OK"
    ;;
  layout-refs)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/refs"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-refs/." "$OUT/refs/"
    cp "$OUT/old/Cargo.lock" "$OUT/refs/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-refs)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== this build writes the references"
    row K2MB_N1_OUT="$OUT/refs" cargo test -p k2-mpc-base --test blob_refs n1_refs_producer -- --ignored --nocapture
    # v0.11.0 and later know doc_blob_refs, so their rewrite and delete take it
    PREV=$(kit_version "$OUT/old")
    echo "== the previous release ($PREV)"
    (cd "$OUT/refs" && K2MB_N1_PREV="$PREV" cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT/refs" cargo test -p k2-mpc-base --test blob_refs n1_refs_after -- --ignored --nocapture
    echo "N-1 REFS OK"
    ;;
  layout-carrier)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/carrier"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-carrier/." "$OUT/carrier/"
    cp "$OUT/old/Cargo.lock" "$OUT/carrier/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-carrier)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    PREV=$(kit_version "$OUT/old")
    echo "== this build writes the carriers"
    row K2MB_N1_OUT="$OUT/carrier" cargo test -p k2-mpc-base --test live_carrier n1_carrier_producer -- --ignored --nocapture
    echo "== the previous release ($PREV)"
    (cd "$OUT/carrier" && K2MB_N1_PREV="$PREV" cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT/carrier" K2MB_N1_PREV="$PREV" cargo test -p k2-mpc-base --test live_carrier n1_carrier_after -- --ignored --nocapture
    echo "N-1 CARRIER OK"
    ;;
  layout-pairing)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/pairing"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-pairing/." "$OUT/pairing/"
    cp "$OUT/old/Cargo.lock" "$OUT/pairing/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-pairing)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== this build writes the pairings"
    row K2MB_N1_OUT="$OUT/pairing" cargo test -p k2-mpc-base --test live_paired n1_pairing_producer -- --ignored --nocapture
    # v0.17.0 and later know carrier_pairings, so their rewrite takes the store
    PREV=$(kit_version "$OUT/old")
    echo "== the previous release ($PREV)"
    (cd "$OUT/pairing" && K2MB_N1_PREV="$PREV" cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT/pairing" cargo test -p k2-mpc-base --test live_paired n1_pairing_after -- --ignored --nocapture
    echo "N-1 PAIRING OK"
    ;;
  layout-index)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/index-consumer"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-index/." "$OUT/index-consumer/"
    cp "$OUT/old/Cargo.lock" "$OUT/index-consumer/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-index)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== this build writes the index rows"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --test blob_index_v2 n1_index_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    (cd "$OUT/index-consumer" && K2MB_N1_OUT="$OUT" cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --test blob_index_v2 n1_index_after -- --ignored --nocapture
    echo "N-1 INDEX OK"
    ;;
  layout-addresses)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/addresses-consumer"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-addresses/." "$OUT/addresses-consumer/"
    cp "$OUT/old/Cargo.lock" "$OUT/addresses-consumer/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-addresses)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    rm -rf "$OUT/ours" "$OUT/theirs"
    echo "== this build purges a name from its comments' addresses"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --test annotations n1_addresses_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    program "$OUT/addresses-consumer" K2MB_N1_OUT="$OUT" cargo run -q
    echo "== this build again"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --test annotations n1_addresses_after -- --ignored --nocapture
    programs_say ADDRESSES
    echo "N-1 ADDRESSES OK"
    ;;
  layout-own)
    TAG=${2:?previous release rev}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/own-consumer"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-own/." "$OUT/own-consumer/"
    cp "$OUT/old/Cargo.lock" "$OUT/own-consumer/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-own)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== this build writes the own-digest rows"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --test blob_index_v2 n1_own_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    (cd "$OUT/own-consumer" && K2MB_N1_OUT="$OUT" cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --test blob_index_v2 n1_own_after -- --ignored --nocapture
    echo "N-1 OWN OK"
    ;;
  layout-demote)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/demote"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-demote/." "$OUT/demote/"
    cp "$OUT/old/Cargo.lock" "$OUT/demote/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-demote)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== forward: this build demotes"
    row K2MB_N1_OUT="$OUT/demote" cargo test -p k2-mpc-base --test demote n1_demote_producer -- --ignored --nocapture
    # the previous release's version: v0.17.0 and later know the demotion's table, so their purge
    # and erasure go through (the consumer and n1_demote_after read it)
    PREV=$(kit_version "$OUT/old")
    echo "== forward: the previous release ($PREV) reads"
    (cd "$OUT/demote" && K2MB_N1_PREV="$PREV" cargo run -q -- read "$OUT/demote")
    echo "== forward: this build again"
    row K2MB_N1_OUT="$OUT/demote" K2MB_N1_PREV="$PREV" cargo test -p k2-mpc-base --test demote n1_demote_after -- --ignored --nocapture
    echo "== reverse: the previous release writes a text doc"
    (cd "$OUT/demote" && cargo run -q -- produce "$OUT/demote")
    echo "== reverse: this build demotes it"
    row K2MB_N1_OUT="$OUT/demote" cargo test -p k2-mpc-base --test demote n1_demote_prev_store -- --ignored --nocapture
    echo "N-1 DEMOTE OK"
    ;;
  layout-format)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/format"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-format/." "$OUT/format/"
    cp "$OUT/old/Cargo.lock" "$OUT/format/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-format)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== this build stamps three stores format 8"
    row K2MB_N1_OUT="$OUT/format" cargo test -p k2-mpc-base --test engine_stamp n1_format_producer -- --ignored --nocapture
    PREV=$(kit_version "$OUT/old")
    echo "== the previous release ($PREV) reads or refuses each, by its read range"
    (cd "$OUT/format" && cargo run -q -- read "$OUT/format")
    echo "== the previous release ($PREV) writes a store of its own"
    (cd "$OUT/format" && cargo run -q -- produce "$OUT/format")
    echo "== this build opens it as before"
    row K2MB_N1_OUT="$OUT/format" cargo test -p k2-mpc-base --test engine_stamp n1_format_after -- --ignored --nocapture
    echo "N-1 FORMAT OK"
    ;;
  layout-shared)
    TAG=${2:?earlier release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/shared"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-shared/." "$OUT/shared/"
    cp "$OUT/old/Cargo.lock" "$OUT/shared/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-shared)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    D="$OUT/shared"
    PREV=$(kit_version "$OUT/old")
    echo "== this build writes shared.redb (n1_shared_producer)"
    K2MB_N1_OUT="$D" cargo test -p k2-mpc-base --lib n1_shared_producer -- --ignored --nocapture
    [ -s "$D/shared.redb" ] || { echo "n1: no shared.redb: the producer didn't run"; exit 1; }
    echo "== the earlier release ($PREV) opens it"
    (cd "$D" && cargo run -q -- read "$D")
    echo "== this build reads both again (n1_shared_after)"
    K2MB_N1_OUT="$D" cargo test -p k2-mpc-base --lib n1_shared_after -- --ignored --nocapture > "$D/after.txt" 2>&1 || { cat "$D/after.txt"; exit 1; }
    cat "$D/after.txt"
    [ "$(grep -c 'N1-SHARED .* goes on' "$D/after.txt")" = 2 ] || { echo "n1: n1_shared_after didn't read both stores"; exit 1; }
    echo "N-1 SHARED against $PREV: both stores read"
    echo "N-1 SHARED OK"
    ;;
  layout-retired)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/retired"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-retired/." "$OUT/retired/"
    cp "$OUT/old/Cargo.lock" "$OUT/retired/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-retired-prev)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    D="$OUT/retired"
    PREV=$(kit_version "$OUT/old")
    echo "== the previous release ($PREV) writes prev.redb"
    (cd "$D" && cargo run -q -- produce "$D")
    echo "== this build reads its rows (n1_retired_prev_rows)"
    row K2MB_N1_OUT="$D" cargo test -p k2-mpc-base --lib n1_retired_prev_rows -- --ignored --nocapture
    echo "N-1 RETIRED PREV OK"
    ;;
  layout-verb-log)
    REV=${2:?previous release rev}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/vlog" "$OUT/vl"
    tree_of "$ROOT" "$REV" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-verb-log/." "$OUT/vlog/"
    cp "$OUT/old/Cargo.lock" "$OUT/vlog/Cargo.lock"
    echo "laid out: $OUT (old = $REV)"
    ;;
  node-verb-log)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    KIT=$(cd "$(dirname "$0")/../.." && pwd)
    PREV=$(kit_version "$OUT/old")
    # from v0.28.0 the release knows the verb log's table: it reads, keeps and erases the logs;
    # before, it refuses a purge, an erasure and a rewrite (the consumer's and the after row's
    # expectation by version)
    KNOWS=$(prev_has "$OUT" 0.28.0)
    # from v0.29.0 its purge leaves the logs as this build's does (the consumer's and the after
    # row's expectation by version)
    P029=$(prev_has "$OUT" 0.29.0)
    # each plant is one kind of release's: on the other it changes nothing, so it isn't run
    case $KNOWS,${MPC_N1_PLANT:-} in
      1,prev-knows-verb-log-table | 0,prev-rewrite-loses-a-verb-log)
        echo "n1.sh: MPC_N1_PLANT $MPC_N1_PLANT isn't for release $PREV (knows the table: $KNOWS)" >&2; exit 2 ;;
    esac
    case ${MPC_N1_PLANT:-} in
      '') echo "plant: none" ;;
      prev-knows-verb-log-table)
        # the previous release's rewrite takes the verb log's table for one it knows, so its
        # purge runs (its layout copy only)
        sh "$KIT/tools/mpc-tools.sh" edit replace-once "$OUT/old/crates/base/src/store/rewrite.rs" \
          '        if !known(t.name()) {' \
          '        if !known(t.name()) && t.name() != "blob_verb_logs" {' \
          || { echo "n1.sh: the plant's line is not in the previous release's store/rewrite.rs" >&2; exit 1; }
        echo "plant: prev-knows-verb-log-table (the previous release's layout copy)" ;;
      prev-rewrite-loses-a-verb-log)
        # the previous release's rewrite leaves the first verb log out (its layout copy only)
        sh "$KIT/tools/mpc-tools.sh" edit replace-once "$OUT/old/crates/base/src/store/rewrite.rs" \
          '            DocRows::Pair(d) if d.name() == "blob_verbs" && blob_verbs_row_dropped() => {' \
          '            DocRows::Pair(d) if d.name() == "blob_verb_logs" || (d.name() == "blob_verbs" && blob_verbs_row_dropped()) => {' \
          || { echo "n1.sh: the plant's line is not in the previous release's store/rewrite.rs" >&2; exit 1; }
        echo "plant: prev-rewrite-loses-a-verb-log (the previous release's layout copy)" ;;
      *) echo "n1.sh: unknown MPC_N1_PLANT $MPC_N1_PLANT" >&2; exit 2 ;;
    esac
    echo "== this build writes the store (a.idx: three agents' verbs with their logs, a person's version on top)"
    row K2MB_N1_OUT="$OUT/vl" cargo test -p k2-mpc-base --test tier0_verbs n1_verb_log_producer -- --ignored --exact --nocapture
    echo "== the previous release ($PREV; knows the verb log's table: $KNOWS) opens it"
    # its kit has the verb log's calls only when it knows the table (the consumer's feature `knows`)
    (cd "$OUT/vlog" && N1_PREV_029=$P029 MPC_N1_PLANT="${MPC_N1_PLANT:-}" cargo run -q $([ "$KNOWS" = 0 ] || echo --features knows) -- "$OUT/vl")
    echo "== this build opens it again"
    row N1_PREV_029=$P029 N1_PREV_KNOWS_VERB_LOG=$KNOWS K2MB_N1_OUT="$OUT/vl" cargo test -p k2-mpc-base --test tier0_verbs n1_verb_log_after -- --ignored --exact --nocapture
    if [ "$KNOWS" = 1 ]; then
      echo "== the other way: the previous release ($PREV) writes a store with logs of its own"
      (cd "$OUT/vlog" && cargo run -q --features knows -- produce "$OUT/vl-prev")
      echo "== this build opens it, as an update does"
      row K2MB_N1_OUT="$OUT/vl-prev" cargo test -p k2-mpc-base --test tier0_verbs n1_verb_log_prev_store -- --ignored --exact --nocapture
    fi
    echo "N-1 VERB LOG OK"
    ;;
  layout-grouped)
    REV=${2:?previous release rev}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/head" "$OUT/grouped" "$OUT/grouped-head"
    tree_of "$ROOT" "$REV" "$OUT/old"
    tree_of "$ROOT" HEAD "$OUT/head"
    for side in old head; do
      sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/$side/Cargo.toml"
      rm "$OUT/$side/Cargo.toml.bak"
    done
    cp -R "$ROOT/tools/n1/consumer-grouped/." "$OUT/grouped/"
    cp "$OUT/old/Cargo.lock" "$OUT/grouped/Cargo.lock"
    cp -R "$ROOT/tools/n1/consumer-grouped-head/." "$OUT/grouped-head/"
    cp "$OUT/head/Cargo.lock" "$OUT/grouped-head/Cargo.lock"
    echo "laid out: $OUT (old = $REV, head = HEAD)"
    ;;
  node-grouped)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    S="$OUT/stores"
    rm -rf "$S"; mkdir -p "$S"
    PREV=$(kit_version "$OUT/old")
    echo "== this build ($(kit_version "$OUT/head")) writes a grouped store and closes it cleanly"
    program "$OUT/grouped-head" cargo run -q -- produce "$S"
    echo "== this build leaves a grouped store without a clean close, then opens it (the recovery)"
    (cd "$OUT/grouped-head" && cargo run -q -- unclean "$S")
    program "$OUT/grouped-head" cargo run -q -- recover "$S"
    # v0.23.0 and later keep the seq floor: they open the stamped store and honour its lost
    # ranges; a release before refuses it at open (the bit unknown)
    KEEPS=$(prev_has "$OUT" 0.23.0)
    if [ "$KEEPS" = 1 ]; then
      echo "== the previous release ($PREV, keeps the seq floor) opens the clean store, and the stamped one past its lost ranges"
    else
      echo "== the previous release ($PREV) opens the clean store and refuses the stamped one"
    fi
    program "$OUT/grouped" N1_PREV_KEEPS_FLOOR=$KEEPS cargo run -q -- read "$S"
    echo "== the previous release ($PREV) writes a store of its own"
    program "$OUT/grouped" cargo run -q -- produce "$S"
    echo "== this build again"
    program "$OUT/grouped-head" N1_PREV_KEEPS_FLOOR=$KEEPS cargo run -q -- after "$S"
    programs_say GROUPED
    echo "N-1 GROUPED OK"
    ;;
  layout-opened)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/opened"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-opened/." "$OUT/opened/"
    cp "$OUT/old/Cargo.lock" "$OUT/opened/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-opened)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== this build writes the pins"
    row K2MB_N1_OUT="$OUT/opened" cargo test -p k2-mpc-base --test opened n1_opened_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    (cd "$OUT/opened" && cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT/opened" cargo test -p k2-mpc-base --test opened n1_opened_after -- --ignored --nocapture
    echo "N-1 OPENED OK"
    ;;
  layout-deleted)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/deleted"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-deleted/." "$OUT/deleted/"
    cp "$OUT/old/Cargo.lock" "$OUT/deleted/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-deleted)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    LEVEL=5
    [ "$(prev_has "$OUT" 0.10.0)" = 0 ] || LEVEL=6
    [ "$(prev_has "$OUT" 0.19.0)" = 0 ] || LEVEL=8
    [ "$(prev_has "$OUT" 0.20.0)" = 0 ] || LEVEL=9
    # a release with packed provenance (store/prov_runs.rs, the newest per-doc table)
    # knows every per-doc table there is; its version number can't say so (a kit's main can be
    # numbered below the release before it)
    KNOWS=0
    [ ! -f "$OUT/old/crates/base/src/store/prov_runs.rs" ] || KNOWS=1
    echo "== this build writes the store (level $LEVEL)"
    row K2MB_N1_LEVEL=$LEVEL K2MB_N1_OUT="$OUT/deleted" cargo test -p k2-mpc-base --lib n1_deleted_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    (cd "$OUT/deleted" && cargo run -q)
    echo "== this build again"
    row N1_PREV_KNOWS_ALL=$KNOWS K2MB_N1_OUT="$OUT/deleted" cargo test -p k2-mpc-base --lib n1_deleted_after -- --ignored --nocapture
    echo "N-1 DELETED OK"
    ;;
  layout-verbs)
    TAG=${2:?previous release rev}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/verbs"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-verbs/." "$OUT/verbs/"
    cp "$OUT/old/Cargo.lock" "$OUT/verbs/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-verbs)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== this build writes the verbs' versions"
    row K2MB_N1_OUT="$OUT/verbs" cargo test -p k2-mpc-base --test tier0_verbs n1_verbs_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    (cd "$OUT/verbs" && cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT/verbs" cargo test -p k2-mpc-base --test tier0_verbs n1_verbs_after -- --ignored --nocapture
    echo "N-1 VERBS OK"
    ;;
  layout-revert)
    TAG=${2:?previous release rev}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/revert"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-revert/." "$OUT/revert/"
    cp "$OUT/old/Cargo.lock" "$OUT/revert/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-revert)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    echo "== this build writes the revert's version"
    row K2MB_N1_OUT="$OUT/revert" cargo test -p k2-mpc-base --test tier0_revert n1_revert_producer -- --ignored --nocapture
    # v0.23.0 and later read a revert's record (record version 2) as the revert it is; a
    # release before reads it as no verb
    KNOWS=$(prev_has "$OUT" 0.23.0)
    echo "== the previous release ($(kit_version "$OUT/old"); knows revert records: $KNOWS)"
    (cd "$OUT/revert" && N1_PREV_KNOWS_REVERT=$KNOWS cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT/revert" cargo test -p k2-mpc-base --test tier0_revert n1_revert_after -- --ignored --nocapture
    echo "N-1 REVERT OK"
    ;;
  # a waiting change's record piece after a purge, read by the previous release (consumer-waiting):
  #   layout-waiting <previous tag> <dir>, then node-waiting <dir> on a build node
  layout-waiting)
    TAG=${2:?previous release rev}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/waiting"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-waiting/." "$OUT/waiting/"
    cp "$OUT/old/Cargo.lock" "$OUT/waiting/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-waiting)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    # from v0.29.0 the previous release reads the waiting change's piece as this build does: its
    # revert applies (the consumer's feature `prev029`, and the after row's expectation)
    P029=$(prev_has "$OUT" 0.29.0)
    echo "== this build purges the history while an agent's change waits"
    row K2MB_N1_OUT="$OUT/waiting" cargo test -p k2-mpc-base --test n1_waiting n1_waiting_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    (cd "$OUT/waiting" && cargo run -q $([ "$P029" = 0 ] || echo --features prev029))
    echo "== this build again"
    row N1_PREV_029=$P029 K2MB_N1_OUT="$OUT/waiting" cargo test -p k2-mpc-base --test n1_waiting n1_waiting_after -- --ignored --nocapture
    echo "N-1 WAITING OK"
    ;;
  layout-undo)
    TAG=${2:?previous release rev}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/undo"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-undo/." "$OUT/undo/"
    cp "$OUT/old/Cargo.lock" "$OUT/undo/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-undo)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    # a release from v0.29.0 knows the history details bit (bit 4) and the packed provenance one
    # (bit 3): it opens the stores holding them; one before refuses each at open, naming the bit
    KNOWS=$(prev_has "$OUT" 0.29.0)
    [ -z "${MPC_N1_PLANT:-}" ] || { echo "n1.sh: MPC_N1_PLANT $MPC_N1_PLANT isn't for this mode" >&2; exit 2; }
    echo "plant: none"
    echo "== this build writes a multi-step undo as one change: with the history details off, and on"
    row K2MB_N1_OUT="$OUT/undo" cargo test -p k2-mpc-base --test n1_undo n1_undo_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"); knows the history details and packed provenance bits: $KNOWS)"
    (cd "$OUT/undo" && N1_PREV_KNOWS_HISTORY_DETAILS=$KNOWS N1_PREV_KNOWS_PACKED=$KNOWS cargo run -q)
    echo "== this build again"
    row K2MB_N1_OUT="$OUT/undo" cargo test -p k2-mpc-base --test n1_undo n1_undo_after -- --ignored --nocapture
    echo "N-1 UNDO OK"
    ;;
  # a doc's original version under the previous release's retention (consumer-original):
  #   layout-original <previous tag> <dir>, then node-original <dir> on a build node
  layout-original)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/original-consumer"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-original/." "$OUT/original-consumer/"
    cp "$OUT/old/Cargo.lock" "$OUT/original-consumer/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-original)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    # from v0.29.0 the previous release keeps and names the original as this build does (the
    # consumer's and the after row's expectation by version)
    P029=$(prev_has "$OUT" 0.29.0)
    echo "== this build writes a doc with its original and 500 versions after it"
    K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --test history n1_original_producer -- --ignored --exact --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    (cd "$OUT/original-consumer" && N1_PREV_029=$P029 K2MB_N1_OUT="$OUT" CARGO_TARGET_DIR="$OUT/target-original" cargo run -q) > "$OUT/prev.txt" 2>&1 || { cat "$OUT/prev.txt"; exit 1; }
    cat "$OUT/prev.txt"
    grep -qE "^N1-CHECKED opened=[1-9][0-9]* read=[1-9][0-9]*$" "$OUT/prev.txt" || { echo "n1.sh: the previous release opened or read nothing" >&2; exit 1; }
    echo "== this build again"
    N1_PREV_029=$P029 K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --test history n1_original_after -- --ignored --exact --nocapture > "$OUT/after.txt" 2>&1 || { cat "$OUT/after.txt"; exit 1; }
    cat "$OUT/after.txt"
    grep -q "^N-1 ORIGINAL this build: " "$OUT/after.txt" || { echo "n1.sh: n1_original_after looked at nothing" >&2; exit 1; }
    echo "N-1 ORIGINAL OK"
    ;;
  # which versions retention keeps, and what the previous release's takes of them (consumer-kept):
  #   layout-kept <previous tag> <dir>, then node-kept <dir> on a build node
  layout-kept)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/kept-consumer"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-kept/." "$OUT/kept-consumer/"
    cp "$OUT/old/Cargo.lock" "$OUT/kept-consumer/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-kept)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    # from v0.29.0 what is never thinned counts towards neither limit there either (the
    # consumer's expectation by version)
    P029=$(prev_has "$OUT" 0.29.0)
    echo "== this build writes a doc its retention has thinned"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --lib n1_kept_producer -- --ignored --nocapture
    echo "== the previous release ($(kit_version "$OUT/old"))"
    program "$OUT/kept-consumer" N1_PREV_029=$P029 K2MB_N1_OUT="$OUT" cargo run -q
    echo "== this build again"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --lib n1_kept_after -- --ignored --nocapture
    programs_say KEPT
    echo "N-1 KEPT OK"
    ;;
  # who wrote a version and who named it, under a release that doesn't know the tables nor the
  # history details bit (consumer-version-authors): it refuses the store written with the details
  # at open, by the bit, and purges and rewrites the one written without them:
  # layout-version-authors <previous tag> <dir>, then
  # node-version-authors <dir> on a build node
  layout-version-authors)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/consumer" "$OUT/version-authors" "$OUT/version-authors-off"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-version-authors/." "$OUT/consumer/"
    cp "$OUT/old/Cargo.lock" "$OUT/consumer/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-version-authors)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    PREV=$(kit_version "$OUT/old")
    if [ -f "$OUT/old/crates/base/src/store/version_authors.rs" ]; then
      echo "N-1 VERSION AUTHORS NOT-APPLICABLE: against $PREV, which knows the tables and does what this build does"
      exit 3
    fi
    echo "== this build writes a live doc and an any-file one, with the history details on and off"
    K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --lib session::version_author_tests::n1_version_authors_producer -- --ignored --exact --nocapture
    echo "== the previous release ($PREV)"
    (cd "$OUT/consumer" && K2MB_N1_OUT="$OUT" CARGO_TARGET_DIR="$OUT/target-consumer" cargo run -q) > "$OUT/prev.txt" 2>&1 || { cat "$OUT/prev.txt"; exit 1; }
    cat "$OUT/prev.txt"
    grep -qE "^N1-CHECKED read=[1-9][0-9]* refused=[1-9][0-9]* cleaned=[1-9][0-9]*$" "$OUT/prev.txt" || { echo "n1.sh: the previous release read, refused or cleaned nothing" >&2; exit 1; }
    echo "== this build again"
    K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --lib session::version_author_tests::n1_version_authors_after -- --ignored --exact --nocapture > "$OUT/after.txt" 2>&1 || { cat "$OUT/after.txt"; exit 1; }
    cat "$OUT/after.txt"
    grep -q "^N-1 VERSION AUTHORS this build: " "$OUT/after.txt" || { echo "n1.sh: n1_version_authors_after looked at nothing" >&2; exit 1; }
    echo "N-1 VERSION AUTHORS OK"
    ;;
  # docs set aside, kept in `meta` rows, under a release that doesn't know them (consumer-aside):
  #   layout-aside <previous tag> <dir>, then node-aside <dir> on a build node
  layout-aside)
    TAG=${2:?previous release tag}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/aside-consumer"
    tree_of "$ROOT" "$TAG" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-aside/." "$OUT/aside-consumer/"
    cp "$OUT/old/Cargo.lock" "$OUT/aside-consumer/Cargo.lock"
    echo "laid out: $OUT (old = $TAG)"
    ;;
  node-aside)
    OUT=${2:?dir}
    OUT=$(cd "$OUT" && pwd)
    PREV=$(kit_version "$OUT/old")
    if [ -f "$OUT/old/crates/base/src/store/aside.rs" ]; then
      echo "N-1 ASIDE NOT-APPLICABLE: against $PREV, which keeps docs set aside as this build does"
      exit 3
    fi
    echo "== this build sets three docs aside, in two spaces"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --lib store::aside::tests::n1_aside_producer -- --ignored --exact --nocapture
    echo "== the previous release ($PREV): a purge, a rewrite, a doc set aside deleted, a space deleted"
    program "$OUT/aside-consumer" K2MB_N1_OUT="$OUT" CARGO_TARGET_DIR="$OUT/target-aside" cargo run -q
    echo "== this build again: every key as it was, then its open erases the deleted docs'"
    row K2MB_N1_OUT="$OUT" cargo test -p k2-mpc-base --lib store::aside::tests::n1_aside_after -- --ignored --exact --nocapture
    programs_say ASIDE
    echo "N-1 ASIDE OK"
    ;;
  # the previous release's open-time sweep and its blob purge, each of which commits
  # `rewrite_pending` before it rewrites the file (consumer-open-paths): layout-open-sweep or
  # layout-blob-purge <previous rev> <dir>, then node-open-sweep or node-blob-purge <dir>
  layout-open-sweep|layout-blob-purge)
    REV=${2:?previous release rev}; OUT=${3:?dir}
    ROOT=$(cd "$(dirname "$0")/../.." && pwd)
    rm -rf "$OUT"; mkdir -p "$OUT/old" "$OUT/open-paths"
    tree_of "$ROOT" "$REV" "$OUT/old"
    sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/old/Cargo.toml"
    rm "$OUT/old/Cargo.toml.bak"
    cp -R "$ROOT/tools/n1/consumer-open-paths/." "$OUT/open-paths/"
    cp "$OUT/old/Cargo.lock" "$OUT/open-paths/Cargo.lock"
    echo "laid out: $OUT (old = $REV)"
    ;;
  node-open-sweep) open_paths open-sweep "${2:?dir}" ;;
  node-blob-purge) open_paths blob-purge "${2:?dir}" ;;
  *) echo "n1.sh: unknown mode $MODE" >&2; exit 2 ;;
esac
