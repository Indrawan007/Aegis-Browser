# Uses the window like a person.
export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
B=$1
Xvfb :99 -screen 0 900x650x24 >/dev/null 2>&1 &
sleep 2
(cd .github/diag && python3 -m http.server 8097 >/dev/null 2>&1 &)
$B http://127.0.0.1:8097/index.html > win.log 2>&1 &
P=$!
sleep 6
W=$(xdotool search --onlyvisible --name Aegis | head -1); echo "window $W"
xdotool windowsize $W 900 650 windowmove $W 0 0 windowfocus $W; sleep 2
t() { echo "$1: $(xdotool getwindowname $W 2>&1)"; import -window root wshot$1.png; }
t 1
xdotool mousemove 300 300; for i in 1 2 3 4 5; do xdotool click 5; done; sleep 2; t 2
xdotool key Home; sleep 1
xdotool mousemove 200 185; sleep 1; t 3
xdotool click 1; sleep 3; t 4
xdotool key alt+Left; sleep 3; t 5
xdotool mousemove 300 185 click 1; sleep 2; t 6
xdotool key ctrl+l; sleep 1; xdotool type "https://tidak-ada.invalid"; xdotool key Return; sleep 4; t 7
xdotool key ctrl+l; sleep 1; xdotool type "example.com"; xdotool key Return; sleep 8; t 8
xdotool key alt+Left; sleep 1; xdotool key alt+Left; sleep 3; t 9
ps aux | grep -c '[p]age-process'
xdotool windowquit $W 2>/dev/null; sleep 1; kill $P 2>/dev/null && echo "had to kill"; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; cat win.log | head -20
