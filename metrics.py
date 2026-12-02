import psutil, os, sqlite3, pathlib
bot_proc = None
for proc in psutil.process_iter(['pid','cmdline']):
    cmd = ' '.join(proc.info.get('cmdline') or [])
    if 'run.py' in cmd or 'bot.py' in cmd:
        bot_proc = proc
        break
if bot_proc:
    p = psutil.Process(bot_proc.pid)
    print('BOT_PID', p.pid)
    print('BOT_RSS_MB', round(p.memory_info().rss/1024/1024,1))
    print('BOT_CPU_PCT', p.cpu_percent(interval=0.5))
else:
    print('BOT_PROC_NOT_FOUND')
m = psutil.virtual_memory()
print('RAM_TOTAL_MB', m.total//1024//1024)
print('RAM_USED_MB', m.used//1024//1024)
print('RAM_PCT', m.percent)
d = psutil.disk_usage('/app/data')
print('DISK_TOTAL_GB', round(d.total/1024**3,2))
print('DISK_USED_GB', round(d.used/1024**3,2))
print('DISK_FREE_GB', round(d.free/1024**3,2))
c = sqlite3.connect('/app/data/usage.db')
print('USERS', c.execute('SELECT COUNT(*) FROM users').fetchone()[0])
print('EVENTS', c.execute('SELECT COUNT(*) FROM events').fetchone()[0])
print('CACHE', c.execute('SELECT COUNT(*) FROM transcript_cache').fetchone()[0])
files = list(pathlib.Path('/app/data/media').rglob('*'))
print('MEDIA_FILES', sum(f.is_file() for f in files))
print('MEDIA_MB', round(sum(f.stat().st_size for f in files if f.is_file())/1024/1024,1))