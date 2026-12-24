export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
B=$1
(cd .github/diag && python3 server.py >/dev/null 2>&1) &
Xvfb :99 -screen 0 1100x800x24 >/dev/null 2>&1 &
sleep 2; openbox >/dev/null 2>&1 &
sleep 1
t() { echo "$1: $(xdotool getactivewindow getwindowname 2>&1)"; import -window root wshot$1.png; }
k() { xdotool key --delay 60 "$@"; sleep 0.5; }
max() { sleep 4; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2; }
S=./target/release/aegis-snapshot
for u in https://www.kompas.com https://www.detik.com; do echo "== $u"
$S --width 1100 --height 800 --full-page $u /tmp/$(echo $u | cut -d. -f2).png > s.log 2>&1
grep -v "^console" s.log | cut -c1-250 | head -20; grep "^console" s.log | cut -c1-200 | sort | uniq -c | sort -rn | head -12; done
$B --profile /tmp/p1 localhost:8000/fit.html > win.log 2>&1 &
P=$!
max; t 1; kill $P; sleep 1
$B --profile /tmp/p2 https://www.kompas.com > win.log 2>&1 &
sleep 25; max; t 2; k Next; sleep 2; t 3
python3 -c "
from PIL import Image
i=Image.open('/tmp/kompas.png'); print(i.size); i.crop((0,0,1100,1600)).resize((550,800)).save('wshot4.png')
i.crop((0,1600,1100,3200)).resize((550,800)).save('wshot5.png')
i=Image.open('/tmp/detik.png'); print(i.size); i.crop((0,0,1100,1600)).resize((550,800)).save('wshot6.png')"
