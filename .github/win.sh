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
w "Budi Santosa"; k Tab; w "rahasia"; k Tab; k space; k Down; t 1
k Down Return; k Tab; k space; k Tab; k Right; k Tab; w "Halo dari"; k Return; w "Makassar"; k shift+Home; t 2
k End; k Tab; k Return; sleep 2; t 3
go "https://www.wikipedia.org" 8; w "Makassar"; k Return; sleep 12; t 4
go "https://html.duckduckgo.com/html/" 8; w "rust browser"; k Return; sleep 10; t 5
go "https://news.ycombinator.com/login" 6; k Tab; w "coba"; import -window root wshot6.png
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; head -20 win.log
