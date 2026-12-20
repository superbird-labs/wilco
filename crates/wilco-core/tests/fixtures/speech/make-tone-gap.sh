#!/bin/sh
# 1 s of 300 Hz tone, 1 s of silence, 1 s of tone, 44.1 kHz stereo, in four formats.
# ffmpeg is needed here only, to make the files the tests read; the tests need none.
set -e
cd "$(dirname "$0")"
graph='sine=f=300:d=1:r=44100[a];anullsrc=r=44100:cl=stereo:d=1[b];sine=f=300:d=1:r=44100[c];[a][b][c]concat=n=3:v=0:a=1,aformat=sample_fmts=s16:channel_layouts=stereo[out]'
make() { ffmpeg -nostdin -v error -y -filter_complex "$graph" -map '[out]' "$@"; }
make -b:a 48k tone-gap.mp3
make tone-gap.flac
make -c:a libvorbis -q:a 0 tone-gap.ogg
make -c:a aac -b:a 48k tone-gap.m4a
