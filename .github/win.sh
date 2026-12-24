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
$B localhost:8000/saved.html > win.log 2>&1 &
P=$!
max; k ctrl+r; sleep 1
$B localhost:8000/ ; echo "second: $?"
go "https://id.wikipedia.org/wiki/Makassar" 9; go "https://example.com" 3; go "localhost:8000/two.html" 2
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P
ls -la ~/.local/share/aegis
$B localhost:8000/saved.html >> win.log 2>&1 &
P=$!
max; c 1076 76; t 1
k Escape; k ctrl+h; sleep 1; t 2
w "makas"; t 3
c 200 243; sleep 9; echo "opened: $(xdotool getactivewindow getwindowname)"
k ctrl+shift+Delete; sleep 1; c 945 319; t 4
k Escape; k Escape; go "localhost:8000/saved.html" 2; k ctrl+shift+n; max; go "localhost:8000/saved.html" 2; k ctrl+r; sleep 1; t 5
k ctrl+h; sleep 1; echo "private: $(xdotool getactivewindow getwindowname)"; wmctrl -c :ACTIVE:; sleep 2
xdotool search --name Aegis windowactivate; sleep 1; k ctrl+shift+Delete; sleep 1; c 945 319; c 857 127; t 6; c 632 224; sleep 1; import -window root wshot5.png; k Escape; go localhost:8000/saved.html 2; import -window root wshot2.png; k ctrl+h; sleep 1; import -window root wshot3.png
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; ls -la ~/.local/share/aegis; head -20 win.log
