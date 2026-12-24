export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
B=$1
Xvfb :99 -screen 0 1100x800x24 >/dev/null 2>&1 &
sleep 2; openbox >/dev/null 2>&1 &
sleep 1
t() { echo "$1: $(xdotool getactivewindow getwindowname 2>&1) $(ps -o rss= -C aegis-desktop | tr '\n' ' ')"; import -window root wshot$1.png; }
$B news.ycombinator.com > win.log 2>&1 &
P=$!
sleep 12; W=$(xdotool getactivewindow); wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2; t 1
xdotool key ctrl+l; sleep 1; xdotool type "https://en.wikipedia.org/wiki/Makassar"; xdotool key Return; sleep 1; t 2; sleep 22; t 3
xdotool mousemove 500 500; for i in 1 2 3 4 5 6 7 8 9 10; do xdotool click 5; done; sleep 3; t 4
xdotool key ctrl+l; sleep 1; xdotool type "https://www.detik.com"; xdotool key Return; sleep 50; t 5
xdotool key ctrl+l; sleep 1; xdotool type "https://doc.rust-lang.org/book/ch03-02-data-types.html"; xdotool key Return; sleep 15; t 6
xdotool key space; sleep 2; t 7
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; head -20 win.log
