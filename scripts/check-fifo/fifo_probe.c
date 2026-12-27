// Does a blocking reader on a FIFO miss the close of a writer that wrote nothing?
// usage: fifo_probe <rounds> <hold_ms> <dir> <reader> [args...]   ("@" = the FIFO's path)
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
static double now(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec+t.tv_nsec/1e9;}
static void ms(int n){struct timespec t={n/1000,(n%1000)*1000000L};nanosleep(&t,0);}
static int gone(pid_t p,double limit){double end=now()+limit;int s;while(now()<end){if(waitpid(p,&s,WNOHANG)==p)return 1;ms(1);}return 0;}
int main(int c,char**v){
  if(c<5)return 2;
  int rounds=atoi(v[1]),hold=atoi(v[2]),hung=0,woke=0,bad=0;double worst=0;char path[1024];
  for(int i=0;i<rounds;i++){
    snprintf(path,sizeof path,"%s/p-%d-%d",v[3],(int)getpid(),i);
    if(mkfifo(path,0600)){perror("mkfifo");return 1;}
    pid_t p=fork();
    if(!p){char*a[64];int n=0;for(int k=4;k<c&&n<63;k++)a[n++]=strcmp(v[k],"@")?v[k]:path;a[n]=0;
      int z=open("/dev/null",O_RDWR);dup2(z,0);dup2(z,1);dup2(z,2);execvp(a[0],a);_exit(127);}
    int fd;double limit=now()+15;
    while((fd=open(path,O_WRONLY|O_NONBLOCK|O_CLOEXEC))<0&&errno==ENXIO&&now()<limit)ms(5);
    if(fd<0){bad++;kill(p,9);waitpid(p,0,0);unlink(path);continue;}
    if(hold)ms(hold);
    close(fd);double t=now();
    if(gone(p,5)){double d=now()-t;if(d>worst)worst=d;}
    else{hung++;                       // still there 5 s after the last writer left
      fd=open(path,O_WRONLY|O_NONBLOCK|O_CLOEXEC);if(fd>=0)close(fd);
      if(gone(p,2))woke++;else{kill(p,9);waitpid(p,0,0);}}
    unlink(path);
  }
  printf("rounds %d hold %d ms reader %s: hung %d (woken by a second open and close: %d), never opened %d, slowest normal end %.0f ms\n",rounds,hold,v[4],hung,woke,bad,worst*1000);
  return 0;
}
