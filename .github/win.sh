export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
B=$1
Xvfb :99 -screen 0 1100x800x24 >/dev/null 2>&1 &
sleep 2; openbox >/dev/null 2>&1 &
sleep 1
t() { echo "$1: $(xdotool getactivewindow getwindowname 2>&1) $(ps -o rss= -C aegis-desktop | tr '\n' ' ')"; import -window root wshot$1.png; }
$B news.ycombinator.com > win.log 2>&1 &
P=$!
sleep 5; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz
xdotool key ctrl+l; sleep 1; xdotool type "https://www.detik.com"; xdotool key Return; sleep 45; t 1
xdotool mousemove 400 400; xdotool key space; xdotool key space; sleep 2; t 2
xdotool key space; xdotool key space; sleep 2;xdotool key space; xdotool key space; sleep 2; t 3
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; head -20 win.log
