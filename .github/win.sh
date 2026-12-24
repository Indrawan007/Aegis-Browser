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
curl -sS -m 20 -o k.html -w "curl %{http_code} %{size_download}\n" https://www.kompas.com 2>&1; head -c 300 k.html
for u in https://www.kompas.com https://www.detik.com; do echo "== $u"
T=$SECONDS; $S --width 1100 --height 800 --full-page $u /tmp/$(echo $u | cut -d. -f2).png > s.log 2>&1; echo "took $((SECONDS-T)) s"
grep -v "^console" s.log | cut -c1-250 | head -20; grep "^console" s.log | cut -c1-200 | sort | uniq -c | sort -rn | head -12; done
$B --profile /tmp/p1 localhost:8000/round.html > win.log 2>&1 &
P=$!
max; t 1; python3 -c "from PIL import Image; i=Image.open('wshot1.png').convert('RGB'); i.crop((0,320,560,540)).resize((1120,440),Image.NEAREST).save('wshot3.png')"; kill $P; sleep 1
if false; then
$B --profile /tmp/p2 https://www.kompas.com > win.log 2>&1 &
T=$SECONDS; for i in $(seq 1 90); do sleep 1; case "$(xdotool getactivewindow getwindowname)" in *Kompas*|*KOMPAS*) break;; esac; done; echo "window after $((SECONDS-T)) s"; max; sleep 5; t 2; xdotool mousemove 550 723; sleep 0.3; xdotool click 1; sleep 1; k Next; sleep 3; t 3; k Next; sleep 3; t 6; cut -c1-300 win.log | tail -5
fi
python3 -c "
from PIL import Image
i=Image.open('/tmp/kompas.png'); print(i.size); i.crop((0,0,1100,1600)).resize((660,960),Image.LANCZOS).save('wshot4.png')
0 and i.crop((0,1600,1100,3200)).resize((660,960),Image.LANCZOS).save('wshot5.png')
i=Image.open('/tmp/detik.png'); print(i.size); i.crop((0,0,1100,1600)).resize((660,960),Image.LANCZOS).save('wshot5.png')"
