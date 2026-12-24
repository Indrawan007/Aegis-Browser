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
$B localhost:8000/size.html > win.log 2>&1 &
P=$!
sleep 4; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2
c() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 1.2; }
t 1
xdotool mousemove 300 330; for i in 1 2 3; do xdotool click 5; sleep 0.4; done; c 240 171; t 2
go "https://id.wikipedia.org/wiki/Makassar" 15; t 3
c 730 96; sleep 5; t 4; w "Gowa"; sleep 6; t 5; k Return; sleep 12; t 6
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; head -20 win.log
