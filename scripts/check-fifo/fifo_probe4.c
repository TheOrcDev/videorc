// Does a blocking reader on a FIFO miss the writer's close? Also after sound, and with a second open and close as the cure.
// Reader "self" is a copy of this program that notes how far it came. A hang prints where the reader stood and who holds the pipe,
// before anything wakes it.
// usage: fifo_probe4 <rounds> <chunks> <gap_us> <cure_ms> <dir> <reader> [args...]   ("@" = the FIFO's path)
//   chunks: pieces of 10 ms of sound (3840 bytes), one per ms, before the close; 0 = close at once
//   gap_us: pause between the last piece (or the open) and the close. 0 = none, as the app does it; 5000 = the possible cure
//   cure_ms: -1 = none; n = open again right after the close, hold it n ms, close
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
static double now(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec+t.tv_nsec/1e9;}
static void ms(int n){struct timespec t={n/1000,(n%1000)*1000000L};nanosleep(&t,0);}
static int gone(pid_t p,double limit){double end=now()+limit;int s;while(now()<end){if(waitpid(p,&s,WNOHANG)==p)return 1;ms(1);}return 0;}
int main(int c,char**v){
  if(c<7)return 2;
  volatile int*stage=mmap(0,4096,PROT_READ|PROT_WRITE,MAP_SHARED|MAP_ANON,-1,0);int self=!strcmp(v[6],"self");setvbuf(stdout,0,_IOLBF,0);
  signal(SIGPIPE,SIG_IGN);static char sound[3840];
  int rounds=atoi(v[1]),chunks=atoi(v[2]),gap=atoi(v[3]),cure=atoi(v[4]),hung=0,woke=0,bad=0;double worst=0;char path[1024];
  for(int i=0;i<rounds;i++){
    snprintf(path,sizeof path,"%s/p-%d-%d",v[5],(int)getpid(),i);
    if(mkfifo(path,0600)){perror("mkfifo");return 1;}
    *stage=0;pid_t p=fork();
    if(!p&&self){static char b[65536];int f=open(path,O_RDONLY);*stage=1;while(read(f,b,sizeof b)>0);*stage=2;_exit(0);}
    if(!p){char*a[64];int n=0;for(int k=6;k<c&&n<63;k++)a[n++]=strcmp(v[k],"@")?v[k]:path;a[n]=0;
      int z=open("/dev/null",O_RDWR);dup2(z,0);dup2(z,1);dup2(z,2);execvp(a[0],a);_exit(127);}
    int fd;double limit=now()+15;
    while((fd=open(path,O_WRONLY|O_NONBLOCK|O_CLOEXEC))<0&&errno==ENXIO&&now()<limit)ms(5);
    if(fd<0){bad++;kill(p,9);waitpid(p,0,0);unlink(path);continue;}
    for(int k=0;k<chunks;k++){
      size_t done=0;while(done<sizeof sound&&now()<limit){ssize_t w=write(fd,sound+done,sizeof sound-done);if(w>0)done+=w;else if(errno==EAGAIN)ms(1);else break;}
      if(k+1<chunks)ms(1);}
    if(gap>0){struct timespec g={gap/1000000,(gap%1000000)*1000L};nanosleep(&g,0);}
    close(fd);double t=now();
    if(cure>=0){fd=open(path,O_WRONLY|O_NONBLOCK|O_CLOEXEC);if(fd>=0){if(cure)ms(cure);close(fd);}}
    if(gone(p,5)){double d=now()-t;if(d>worst)worst=d;}
    else{hung++;                       // still there 5 s after the last writer left
      struct stat st;char cmd[1500];stat(path,&st);
      printf("HANG round %d reader %d inode %llu%s\n",i,(int)p,(unsigned long long)st.st_ino,!self?"":*stage==0?": stands in open()":*stage==1?": stands in read()":": was done");
      snprintf(cmd,sizeof cmd,"exec 2>&1; [ -x /usr/bin/sample ] && /usr/bin/sample %d 1 10 | grep -E '^ +[0-9]+ ' | head -40; echo 'HANG who has the pipe:'; lsof -n -P -w -p %d; lsof -n -P -w -u $(id -u) | grep -E 'FIFO|PIPE' | grep -v ' txt ' | head -60; echo 'HANG end of the list'",(int)p,(int)p);
      if(system(cmd))printf("HANG the look failed\n");
      fd=open(path,O_WRONLY|O_NONBLOCK|O_CLOEXEC);if(fd>=0)close(fd);
      if(gone(p,2))woke++;else{kill(p,9);waitpid(p,0,0);}}
    unlink(path);
  }
  printf("rounds %d chunks %d gap %d us cure %d ms reader %s: hung %d (woken by a second open and close: %d), never opened %d, slowest normal end %.0f ms\n",rounds,chunks,gap,cure,v[6],hung,woke,bad,worst*1000);
  return 0;
}
