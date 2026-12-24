export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
B=$1
(cd .github/diag && python3 server.py >/dev/null 2>&1) &
Xvfb :99 -screen 0 1100x800x24 >/dev/null 2>&1 &
sleep 2; openbox >/dev/null 2>&1 &
sleep 1
t() { echo "$1: $(xdotool getactivewindow getwindowname 2>&1)"; import -window root wshot$1.png; }
k() { xdotool key --delay 60 "$@"; sleep 0.5; }
c() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 1.2; }
max() { sleep 4; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2; }
cpu() { ps -eo pid,args | grep '[a]egis-desktop' | awk '{print $1}' > p; a=$(cat $(sed 's|.*|/proc/&/stat|' p) | awk '{s+=$14+$15} END{print s}'); sleep 5; b=$(cat $(sed 's|.*|/proc/&/stat|' p) | awk '{s+=$14+$15} END{print s}'); echo "$1: $(( (b-a)/5 ))% of a core; $(top -b -H -d 3 -n 2 -w 200 | awk '/^top/{n++} n==2 && /aegis|llvmpipe/ && $9>0.5{print $NF, $9}' | sort | head -8 | tr '\n' ' '), $(cat $(sed 's|.*|/proc/&/status|' p) | awk '/VmRSS/{printf "%d MB ",$2/1024}')"; }
$B --profile /tmp/p1 localhost:8000/moving.html > win.log 2>&1 &
P=$!
max; t 1; sleep 0.4; t 2; cpu "moving page"; k End; sleep 1; cpu "scrolled away"; k Home; sleep 1; cpu "back"; k ctrl+t; sleep 1; cpu "in a hidden tab"
kill $P; sleep 1
for s in www.detik.com www.kompas.com www.tempo.co; do
  ./target/release/aegis-snapshot --width 1100 --height 800 --full-page https://$s /tmp/s.png > s.log 2>&1
  echo "$s: $(grep -c 'failed to load image' s.log) images failed"; grep 'failed to load image' s.log | sed -E 's/.*: ([^:]*(: [^:]*)?)$/\1/' | sort | uniq -c | sort -rn | head -5
  grep 'failed to load image' s.log | cut -c1-170 | head -4
  python3 -c "
from PIL import Image
i=Image.open('/tmp/s.png'); print(i.size); i.crop((0,0,1100,2400)).resize((550,1200)).save('wshot'+{'www.detik.com':'3','www.kompas.com':'4','www.tempo.co':'5'}['$s']+'.png')"
done
