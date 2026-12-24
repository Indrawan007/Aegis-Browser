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
c() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 1.2; }
max() { sleep 4; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2; }
$B localhost:8000/site.html > win.log 2>&1 &
P=$!
max; c 142 76; c 437 377; t 1; c 380 377; t 2
c 142 187; sleep 2; k Escape; c 62 330; c 62 304; t 3; c 142 76; t 4
c 142 187; sleep 2; c 142 213; sleep 2; c 142 240; sleep 2; k Escape; sleep 1; t 5
kill $P; sleep 2
$B https://example.com localhost:8000/site.html >> win.log 2>&1 &
P=$!
max; c 142 76; t 6
