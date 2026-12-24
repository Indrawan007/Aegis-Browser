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
curl -sL --compressed -A 'Aegis/0.1' https://www.kompas.com -o k.html
S=./target/release/aegis-snapshot
$S --width 1100 --height 800 --full-page https://www.kompas.com /tmp/s.png > s.log 2>&1
grep -iE "jquery|modernizr" s.log | cut -c1-900
cd .github/diag; cp /tmp/none x 2>/dev/null; curl -s https://asset.kompas.com/data/2017/wp/js/jquery-1.12.0.min.js -o jq.js
echo '<!doctype html><body><script src=jq.js></script><script>console.log("jq", typeof jQuery); $(function(){ $("body").append("<p class=a>ok</p>"); console.log($(".a").text(), $(".a").css("display")) })</script>' > jq.html
cd ../..; $S http://localhost:8000/jq.html /tmp/j.png 2>&1 | cut -c1-900
python3 -c "
from PIL import Image
i=Image.open('/tmp/s.png'); i.crop((0,400,1100,1700)).save('wshot4.png')"
