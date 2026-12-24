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
$B localhost:8000/form.html > win.log 2>&1 &
P=$!
sleep 4; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2
c() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 1.2; }
c 500 200; w "Siti"; c 500 360; sleep 0.5; xdotool mousemove 400 443; sleep 0.5; t 1; c 400 443; c 300 405; c 460 405; c 500 480; w "satu dua"; t 2
c 320 577; sleep 1; t 3
go "https://en.wikipedia.org/wiki/Makassar" 14; c 781 96; sleep 1; w "sulawesi sel"; sleep 6; t 4
go "https://old-search.marginalia.nu/" 8; w "rust browser engine"; k Return; sleep 10; t 5
go "https://id.wikipedia.org/w/index.php?title=Istimewa:Masuk_log" 12; k Tab; import -window root wshot6.png
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; head -20 win.log
