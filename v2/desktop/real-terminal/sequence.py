"""One random sequence in a real GNOME terminal widget (VTE): printing, resizing, a phone that takes over and leaves.
Every numbered line must still be in the terminal afterwards, once, whole and in order. Started by run.sh.
LK_BIN=/bin/bash runs the same steps without Linkable, to see what the terminal does on its own."""
import gi,os,sys,time,socket,struct,json,re,glob,random
gi.require_version("Gtk","4.0"); gi.require_version("Vte","3.91")
from gi.repository import Gtk,Vte,GLib,Gio,Gdk
BIN=os.environ["LK_BIN"]; seed=int(sys.argv[1]) if len(sys.argv)>1 else 1; rnd=random.Random(seed)
PLAIN=BIN.endswith("bash"); REP=sys.argv[2] if len(sys.argv)>2 else ""
ctx=GLib.MainContext.default()
def spin(s):
    e=time.time()+s
    while time.time()<e:
        while ctx.pending(): ctx.iteration(False)
        time.sleep(.004)
Gtk.init()
win=Gtk.Window(); win.set_decorated(False); fixed=Gtk.Fixed(); win.set_child(fixed); term=Vte.Terminal(); term.set_scrollback_lines(100000); term.set_size(90,24); fixed.put(term,0,0); win.present(); spin(.3); term.set_size_request(90*term.get_char_width(),24*term.get_char_height()); spin(.4); assert term.get_column_count()>=88,term.get_column_count()
env=[f"{k}={v}" for k,v in os.environ.items() if k not in("SHELL",)]+["SHELL=/bin/bash","TERM=xterm-256color","COLORTERM=truecolor","VTE_VERSION=8000"]
rc=os.path.expanduser("~/.bashrc"); open(rc,"w").write("PS1='$ '\nshow(){ for i in $(seq $1 $2); do printf 'L%05d ' $i; printf 'x%.0s' $(seq $((i%7*23))); echo '|'; done; }\n")
got={}
term.spawn_async(Vte.PtyFlags.DEFAULT,os.path.expanduser("~"),[BIN],env,GLib.SpawnFlags.DEFAULT,None,None,-1,None,lambda *a: got.update(pid=a[1],err=a[2]))
spin(1.2)
def size(c,r):
    term.set_size(c,r); term.set_size_request(c*term.get_char_width(),r*term.get_char_height()); spin(.25)
def full():
    a=term.get_vadjustment(); t=term.get_text_range_format(Vte.Format.TEXT,int(a.get_lower()),0,int(a.get_upper()),term.get_column_count())
    return t[0] if isinstance(t,tuple) else t
class Phone:
    def __init__(s,c,r):
        s.s=socket.socket(socket.AF_UNIX); s.s.connect(glob.glob(os.environ["XDG_RUNTIME_DIR"]+"/linkable/terms/*.sock")[0]); s.js({"t":"attach","viewer":"phone","cols":c,"rows":r}); s.s.setblocking(False); s.n=0
    def f(s,k,b): s.s.setblocking(True); s.s.sendall(struct.pack(">IB",len(b)+1,k)+b); s.s.setblocking(False)
    def js(s,o): s.f(1,json.dumps(o).encode())
    def drain(s):
        try:
            while True:
                d=s.s.recv(1<<20)
                if not d: break
                s.n+=len(d)
        except BlockingIOError: pass
    def type(s,t): s.f(0x10,t.encode())
def wait(ph,sec):
    e=time.time()+sec
    while time.time()<e:
        if ph: ph.drain()
        spin(.03)
n=0; ph=None; log=[]
def idle():
    e=time.time()+4
    while time.time()<e:
        if n==0 or f"L{n:05d} " in full().replace("\n",""): break
        wait(ph,.05)
    wait(ph,.05)
def emit(who):
    global n
    if os.environ.get("LK_IDLE"): idle()
    k=rnd.choice([3,17,40,120]); a,b=n+1,n+k; n=b; cmd=f"show {a} {b}\n"; log.append(f"{who}:{a}-{b}")
    (ph.type(cmd.replace("\n","\r")) if who=="phone" else term.feed_child(cmd.replace("\n","\r").encode()))
emit("pc"); wait(None,.5)
for step in range(14):
    act=rnd.choice(["resize","resize","pc","phone","phone","leave","midresize"])
    if act=="resize": s=(rnd.randint(40,130),rnd.randint(10,38)); size(*s); log.append(f"size{s}")
    elif act=="pc": emit("pc")
    elif act=="midresize": emit("phone" if ph else "pc"); spin(.02); s=(rnd.randint(40,130),rnd.randint(10,38)); size(*s); log.append(f"mid{s}")
    elif act=="phone":
        if PLAIN: emit("pc"); wait(None,.4)
        elif not ph: ph=Phone(rnd.randint(38,60),rnd.randint(14,40)); wait(ph,.2); ph.js({"t":"take"}); log.append("take"); wait(ph,.2)
        if not PLAIN: emit("phone")
    elif act=="leave" and ph: ph.s.close(); ph=None; log.append("leave")
    wait(ph,rnd.choice([.05,.4]))
    if os.environ.get("LK_TRACE"):
        x=[int(v) for v in re.findall(r"L(\d{5}) ",full().replace("\n",""))]; a=term.get_vadjustment(); print("  ",log[-1],"| first",x[:1],"last",x[-1:],"count",len(x),"of",n,"| rows",int(a.get_lower()),int(a.get_upper()),"cols",term.get_column_count())
if ph: ph.s.close(); ph=None; log.append("leave")
wait(None,1.0); term.feed_child(b"echo THE-END\r"); wait(None,.8)
text=full(); flat=text.replace("\n",""); ids=[int(x) for x in re.findall(r"L(\d{5}) ",flat)]
bodies=dict((int(a),b) for a,b in re.findall(r"L(\d{5}) (x*)\|",flat))
missing=[i for i in range(1,n+1) if i not in ids]; dup=sorted({i for i in ids if ids.count(i)>1}); order=ids==sorted(ids); bad=[i for i in range(1,n+1) if i in bodies and len(bodies[i])!=max(1,i%7*23)]; broken=[i for i in ids if i not in bodies]
ok=not(missing or dup or bad or broken) and order and "THE-END" in text
print(f"seed {seed}{REP} {'OK' if ok else 'FAIL'} lines {n} missing {len(missing)}{missing[:6]} repeated {len(dup)}{dup[:6]} broken {len(bad)+len(broken)}{(bad+broken)[:5]} order {order}")
if not ok:
    print("   "+" ".join(log)); open(os.environ["LK_OUT"]+f"/fail-{seed}{REP}.txt","w").write(text)
term.feed_child(b"exit\r"); spin(.4)
