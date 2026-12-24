export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
B=$1
(cd .github/diag && python3 server.py >/dev/null 2>&1) &
Xvfb :99 -screen 0 1100x800x24 >/dev/null 2>&1 &
sleep 2; openbox >/dev/null 2>&1 &
sleep 1
t() { echo "$1: $(xdotool getactivewindow getwindowname 2>&1)"; import -window root wshot$1.png; }
k() { xdotool key --delay 60 "$@"; sleep 0.5; }
c() { xdotool mousemove $1 $2; sleep 0.3; xdotool click 1; sleep 1.2; }
max() { sleep 4; wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz; sleep 2; }
cpu() { ps -eo pid,args | grep '[a]egis-desktop' | awk '{print $1}' > p; a=$(cat $(sed 's|.*|/proc/&/stat|' p) | awk '{s+=$14+$15} END{print s}'); sleep 5; b=$(cat $(sed 's|.*|/proc/&/stat|' p) | awk '{s+=$14+$15} END{print s}'); echo "$1: $(( (b-a)/5 ))% of a core; $(top -b -H -d 3 -n 2 -w 200 | awk '/^top/{n++} n==2 && /aegis|llvmpipe/ && $9>0.5{print $NF, $9}' | sort | head -8 | tr '\n' ' '), $(cat $(sed 's|.*|/proc/&/status|' p) | awk '/VmRSS/{printf "%d MB ",$2/1024}')"; }
S=./target/release/aegis-snapshot
$S --width 1100 --height 800 --full-page https://www.kompas.com /tmp/s.png > s.log 2>&1
grep -v "^console" s.log | cut -c1-330 | head -40
cd .github/diag
for v in 1.12.0 2.2.4 3.7.1; do mkdir -p q$v; curl -sL https://registry.npmjs.org/jquery/-/jquery-$v.tgz | tar xz -C q$v
echo '<!doctype html><body><script src=q'$v'/package/dist/jquery.min.js></script><script>$(function(){ $("body").append("<p class=a>ok</p><form><input name=n value=5></form>"); $(document).on("click",".a",function(){ console.log("clicked", $(this).index()) }); $(".a").trigger("click").addClass("b").attr("title","t").css("color","red").data("k",1); console.log($.fn.jquery, $(".a:visible").length, $(".b").text(), $(".a").css("display"), $("form").serialize(), $(".a").width()>0, $(".a").hide().is(":visible"), $(".a").data("k")); $.get("moving.html").done(function(t){ console.log("got", t.length>9) }) })</script>' > jq.html
../../$S http://localhost:8000/jq.html /tmp/j.png 2>&1 | cut -c1-500; done; cd ../..
$B --profile /tmp/p1 localhost:8000/moving.html > win.log 2>&1 &
P=$!
max; t 1; kill $P; sleep 1
$B --profile /tmp/p2 https://www.detik.com > win.log 2>&1 &
sleep 25; max; t 3; k Next; sleep 2; t 5
python3 -c "
from PIL import Image
i=Image.open('/tmp/s.png'); i.crop((0,400,1100,1700)).resize((550,650)).save('wshot4.png')"
