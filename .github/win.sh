export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
B=$1
(cd .github/diag && python3 server.py >/dev/null 2>&1) &
Xvfb :99 -screen 0 1100x800x24 >/dev/null 2>&1 &
sleep 2; openbox >/dev/null 2>&1 &
sleep 1
t() { echo "$1: $(xdotool getactivewindow getwindowname 2>&1)"; import -window root wshot$1.png; }
k() { xdotool key --delay 60 "$@"; sleep 0.5; }
w() { xdotool type --delay 40 "$1"; sleep 0.7; }
go() { xdotool key ctrl+l; sleep 1; xdotool type "$1"; xdotool key Return; sleep $2; }
$B localhost:8000/tabs.html localhost:8000/two.html > win.log 2>&1 &
P=$!
sleep 4; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2
c() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 1.2; }
t 1
xdotool keydown ctrl; c 60 193; xdotool keyup ctrl; xdotool mousemove 60 243; sleep 0.3; xdotool click 2; sleep 1.5; t 2
c 60 293; sleep 1; t 3
k ctrl+w; c 60 343; sleep 1; k ctrl+w; k ctrl+shift+t; sleep 1.5; t 4
k ctrl+3; go "https://id.wikipedia.org/wiki/Makassar" 12; t 5
for i in $(seq 14); do k ctrl+t; done; k ctrl+3
echo "before $(ps aux | grep -c '[p]age-process')"; pkill -n -f '[p]age-process'; sleep 1; echo "after $(ps aux | grep -c '[p]age-process')"
c 300 500; sleep 1; t 6; k ctrl+4; c 80 207; echo "alive: $(xdotool getactivewindow getwindowname)"; for i in $(seq 18); do k ctrl+w; done; echo "last: $(xdotool getactivewindow getwindowname)"; k ctrl+w; sleep 1; kill -0 $P 2>/dev/null && echo "still open"
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; head -20 win.log
