#!/bin/bash
# Makes a real NTFS drive image on Linux, fills it with files, and checks the index scan against
# what the file system itself reports. Needs ntfs-3g and permission to mount.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -q --release -p sniffer-cli
cli=$PWD/target/release/sniffer-cli
work=$(mktemp -d); m=$work/mnt; mkdir "$m"
trap 'umount "$m" 2>/dev/null || true; rm -rf "$work"' EXIT
fail=0
for cluster in 512 4096 65536; do
  img=$work/$cluster.img
  truncate -s 600M "$img"
  mkntfs -F -Q -q -c $cluster "$img" >/dev/null 2>&1
  ntfs-3g -o compression "$img" "$m"
  mkdir -p "$m/many" "$m/deep/ünï/日本語" "$m/packed"
  # Many files, with big ones in between and half deleted, so the index ends up in pieces.
  python3 - "$m" <<'P'
import os,sys,random
m=sys.argv[1];random.seed(1)
for i in range(12000):
    with open(f"{m}/many/file number {i} with a long name.dat","wb") as f: f.write(b"x"*random.choice([0,10,700,5000,20000]))
    if i%3000==0:
        with open(f"{m}/block{i}","wb") as f: f.write(os.urandom(9_000_000))
for i in range(0,12000,2): os.remove(f"{m}/many/file number {i} with a long name.dat")
p=m+"/deep"
for i in range(60): p+=f"/level {i:02}"; os.mkdir(p)
open(p+"/bottom","wb").write(b"y"*12345)
open(m+"/deep/ünï/日本語/ファイル.txt","wb").write(b"z"*50000)
with open(m+"/sparse","wb") as f: f.seek(200_000_000); f.write(b"end")
# Written in turns, so each is in thousands of pieces and needs extra index records.
fs=[open(f"{m}/pieces{k}","wb",buffering=0) for k in range(3)]
for i in range(1500):
    for f in fs: f.write(os.urandom(4096)); 
for f in fs: f.close()
open(m+"/linked","wb").write(b"l"*300_000)
os.makedirs(m+"/links")
for i in range(30): os.link(m+"/linked",f"{m}/links/another name for the same file {i}")
P
  if [ $cluster -le 4096 ]; then
    setfattr -h -v 0x00080000 -n system.ntfs_attrib_be "$m/packed" 2>/dev/null || true
    head -c 5000000 /dev/zero > "$m/packed/zeros" || true
  fi
  sync
  # Every file: path, length, bytes on disk. The first name met stands for a linked file.
  (cd "$m" && find . -type f -printf '%P\t%s\t%b\t%n\n') | awk -F'\t' '{print $1"\t"$2"\t"$3*512"\t"$4}' | sort > "$work/want"
  umount "$m"
  "$cli" "$img" --list | sort > "$work/got"
  "$cli" "$img" | sed -n 1,9p | sed "s/^/[$cluster] /"
  python3 - "$work/want" "$work/got" $cluster <<'P' || fail=1
import sys
want,got,cl=sys.argv[1],sys.argv[2],int(sys.argv[3])
g={}
for l in open(got,encoding="utf8"):
    p,s,d=l.rstrip("\n").split("\t"); g[p]=(int(s),int(d))
bad=[];n=0;links=0
for l in open(want,encoding="utf8"):
    p,s,d,k=l.rstrip("\n").split("\t"); s,d=int(s),int(d); n+=1
    if int(k)>1: links+=p in g; continue
    if p not in g: bad.append(("missing",p)); continue
    gs,gd=g[p]
    if gs!=s: bad.append(("length",p,s,gs))
    # Small files live inside the index: they take no clusters, whatever stat rounds them to.
    if gd!=d and not (gd==0 and s<1024) : bad.append(("disk",p,s,d,gd))
print(f"[{cl}] checked {n} files, wrong: {len(bad)}, linked file counted {links} time(s)")
for b in bad[:8]: print("   ",b)
sys.exit(bool(bad) or links!=1)
P
done
exit $fail
