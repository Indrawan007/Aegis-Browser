export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
B=$1
(cd .github/diag && python3 -m http.server 8000 >/dev/null 2>&1) &
Xvfb :99 -screen 0 1100x800x24 >/dev/null 2>&1 &
sleep 2; openbox >/dev/null 2>&1 &
sleep 1
cpu() { local a=$(ps -eo comm,args,cputimes | awk '/[a]egis-deskto/{s+=$NF} END{print s+0}'); sleep $1; local b=$(ps -eo comm,args,cputimes | awk '/[a]egis-deskto/{s+=$NF} END{print s+0}'); echo "cpu in $1 s: $((b-a)) s"; }
t() { echo "$1: $(xdotool getactivewindow getwindowname 2>&1) rss $(ps -o rss= -C aegis-desktop | tr '\n' ' ')"; import -window root wshot$1.png; }
c() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 1.2; }
go() { xdotool key ctrl+l; sleep 1; xdotool type "$1"; xdotool key Return; sleep $2; }
$B localhost:8000 > win.log 2>&1 &
P=$!
sleep 4; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2
t 1
import -window root find.png
python3 - > pos.txt <<'PY'
from PIL import Image
im=Image.open('find.png').convert('RGB')
W,H=im.size
rows={}
for y in range(100,H):
    n=[x for x in range(0,W) if im.getpixel((x,y))==(0xe8,0xee,0xf7)]
    if len(n)>20: rows.setdefault(y,(n[0],n[-1]))
out=[];last=-9
for y in sorted(rows):
    if y-last>3: out.append([y,y,rows[y]])
    out[-1][1]=y; last=y
for a,b,(l,r) in out: print((a+b)//2,l,r)
PY
cat pos.txt
read y1 l1 r1 < <(sed -n 1p pos.txt); read y2 l2 r2 < <(sed -n 2p pos.txt); read y3 l3 r3 < <(sed -n 3p pos.txt)
[ -n "$y3" ] && c $((l3+20)) $y3 ; sleep 1
[ -n "$y3" ] && c $((l3+20)) $((y3-42))
[ -n "$y2" ] && c $((r2-20)) $y2
[ -n "$y1" ] && c $((l1+20)) $y1
t 2; cpu 10
[ -n "$y1" ] && c $((l1+40)) $((y1+42)); sleep 1; echo "after link: $(xdotool getactivewindow getwindowname)"
xdotool key alt+Left; sleep 2; echo "after back: $(xdotool getactivewindow getwindowname)"
go "https://en.wikipedia.org/wiki/Rust_(programming_language)" 12
cpu 10; c 30 90; sleep 3; t 3
go "https://www.detik.com" 45; t 4; cpu 20
xdotool mousemove 400 400; xdotool key space; xdotool key space; sleep 3; t 5
go "https://news.ycombinator.com" 6; cpu 10; echo "hn $(xdotool getactivewindow getwindowname)"
wmctrl -c :ACTIVE:; sleep 2; kill -0 $P 2>/dev/null && echo "had to kill" && kill $P; sleep 1
echo "left $(ps aux | grep -c '[p]age-process')"; head -20 win.log
