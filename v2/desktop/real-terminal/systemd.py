"""Shares a terminal under the user's real systemd, closes its window, attaches again and stops it.
Usage: systemd.py PATH-TO-linkable. Creates one temporary terminal in the real session."""
import os,pty,time,select,subprocess,re,signal,fcntl,termios,struct
import sys,tempfile
B=os.path.abspath(sys.argv[1]); MARK=tempfile.mktemp(); run=lambda *a: subprocess.run(a,capture_output=True,text=True)
def spawn(*args):
    pid,fd=pty.fork()
    if pid==0: os.execve(B,[B,*args],dict(os.environ,TERM="xterm-256color",LK_MARK="env-is-passed"))
    fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",30,100,0,0)); return pid,fd
def read(fd,t):
    out=b"";e=time.time()+t
    while time.time()<e:
        if select.select([fd],[],[],.1)[0]:
            try: out+=os.read(fd,65536)
            except OSError: break
    return re.sub(rb"\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b\[[0-9;?<>=:]*[a-zA-Z@`]|\x1b.",b"",out).decode(errors="replace")
print("before:",repr(run(B,"list").stdout)); p,f=spawn(); print("start:",repr(read(f,2.0))[:300])
os.write(f,b"echo mark=$LK_MARK; pwd; echo pid $$; ulimit -n\r"); out=read(f,1.2); print(repr(out)[-300:]); sh=re.search(r"pid (\d+)\r",out); sh=sh and int(sh.group(1))
l=run(B,"list").stdout; print("list:",l); i=re.search(r"^\s*([a-z0-9]{6})",l,re.M).group(1)
print("cgroup:",open(f"/proc/{sh}/cgroup").read().strip()); print(run("systemctl","--user","list-units","--no-legend","*inkable*").stdout)
os.write(f,f"sleep 1; echo survived > {MARK}\r".encode()); time.sleep(.2); os.close(f); time.sleep(.3)
try: print("window process:",os.waitpid(p,os.WNOHANG))
except Exception as e: print(e)
time.sleep(1.5); print("shell alive after closing the window:",os.path.exists(f"/proc/{sh}"),"| command finished:",os.path.exists(MARK))
p,f=spawn("attach",i); print("attach:",repr(read(f,1.2))[-300:]); print("stop:",run(B,"stop",i)); print("window says:",repr(read(f,.8))[-120:]); time.sleep(.3)
print("after:",repr(run(B,"list").stdout),"shell alive:",os.path.exists(f"/proc/{sh}")); print("units left:",repr(run("systemctl","--user","list-units","--all","--no-legend","*inkable*").stdout))
if os.path.exists(MARK): os.remove(MARK)
