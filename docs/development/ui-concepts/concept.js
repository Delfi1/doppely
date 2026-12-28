const $=s=>document.querySelector(s),params=new URLSearchParams(location.search);
const modes=['LAB/OS','RETRO LAB','HOLO','МИД / GREEN'],slugs=['lab','retro','holo','green'],tabs=['Задания','Смена','Подключение','Лобби','HUD','Жесты','Тревога','Итоги','Финал','Руководство','Сыворотка','Костюм','Меню','Настройки','Выход'],lights=['Штатный свет','Темнота','Аварийный свет']
let style=+(params.get('s')??3),page=+(params.get('p')||0),light=+(params.get('l')||0);
if(params.has('solo'))document.body.classList.add('solo')
const about=['Графитовый прибор с отдельным блоком действий. Статус можно прочитать по форме значка и подписи.','Монохромный терминал. Номер строки, сегментная шкала и инверсия выделяют действие.','Проекция с открытыми краями. Радиальные шкалы, световые контуры и плотная подложка под текстом.','Проекция над запястьем. Выбирайте задачи, главы руководства и кнопки меню прямо в голограмме.']
const key=t=>'<span class="key">'+t+'</span>',tag=t=>'<div class="tag">'+t+'</div>',row=(a,b)=>'<div class="row"><div>'+a+'</div><div>'+b+'</div></div>',bar=n=>'<div class="meter"><i style="width:'+n+'%"></i></div>',act=t=>'<div class="action">'+t+'</div>',sm=t=>'<small>'+t+'</small>',big=t=>'<div class="big">'+t+'</div>',warn=t=>'<div class="warning">⚠　'+t+'</div>',task=(a,b)=>'<div class="task row"><span>'+a+'</span><b>'+b+'</b></div>'
const icon=(i)=>'<svg viewBox="0 0 24 24" class="glyph"><path d="'+['M9 2h6m-5 0v8L3 21h18l-7-11V2M7 15h10','M3 8l9-5 9 5v10l-9 5-9-5zM3 8l9 5 9-5M12 13v10','M3 12h18M12 3v18','M3 12l6 6L21 5','M12 2l10 19H2zM12 8v6m0 2v2'][i]+'"/></svg>'
const sections=[0,1,10,11,9],jobs=['Доставка','Генератор','Сортировка','Проверка','Анализ'],states=['Готово','В работе','Назначено','Учтено','Учтено']
let job=0,vol=70,topic=0
const guide=['Костюмы','Доппельгангер','Сыворотка','Конец смены'],articles=['Костюмы меняются каждый день. Наведите взгляд на номер на спине и нажмите F, чтобы записать его. Сохранить можно один номер.','Доппельгангер выглядит как сотрудник. Следите за действиями. Номер костюма сам по себе не раскрывает роль. Для связи используйте жесты Q.','Заполните четыре колбы вместе с коллегами. Смешайте содержимое в центрифуге, затем заправьте инъектор. Ошибка при выборе цели может стоить сотруднику жизни.','Подтвердите готовые задания на МИД с помощью E. До 21:00 вернитесь в казармы. За каждого опоздавшего команда получает 5 штрафных очков.']
function setPage(n){page=n;draw()}
function projection(i){
 const id='rays'+i
 return '<div class="projector"><svg viewBox="0 0 1280 720"><defs><linearGradient id="'+id+'" x2="0" y2="1"><stop stop-color="currentColor" stop-opacity=".015"/><stop offset=".65" stop-color="currentColor" stop-opacity=".15"/><stop offset="1" stop-color="currentColor" stop-opacity=".74"/></linearGradient></defs><path d="M204 534 L1030 473 L634 564 L550 574Z" fill="url(#'+id+')"/>'+Array.from({length:31},(_,k)=>'<path d="M'+(550+k*2.8)+' '+(574-k*.33)+' L'+(215+k*27)+' '+(533-k*1.9)+'" stroke="currentColor" opacity="'+(k%5==0?.33:.08)+'" stroke-width=".8"/>').join('')+'<ellipse cx="592" cy="570" rx="60" ry="14" fill="none" stroke="currentColor" transform="rotate(-6 592 570)"/></svg></div>'
}
function mid(i){
 const btn=(t,js,on=false)=>'<button class="'+(on?'sel':'')+'" onclick="'+js+'">'+t+'</button>'
 const nav=sections.map(n=>btn(tabs[n],'setPage('+n+')',n===page)).join('')
 const rail=(items,field,idx)=>'<div class="rail">'+items.map((x,j)=>btn((i==1?'0'+(j+1)+'　':'')+x+(field=='job'?'<span>'+states[j]+'</span>':''),field+'='+j+';draw()',idx==j)).join('')+'</div>'
 const pair=(a,b)=>'<div class="pair">'+a+'<div class="detail">'+b+'</div></div>'
 const gauge=(label,n,m)=>'<div>'+row(sm(label),'<b>'+n+' / '+m+'</b>')+bar(n*100/m)+'</div>'
 const back=btn('← Назад','setPage(12)')
 let body
 if(page==0)body=pair(rail(jobs,'job',job),tag('Задание 0'+(job+1)+' / 05')+big(jobs[job])+'<div>'+['Посылка доставлена. Подтвердите работу, чтобы получить 15 очков.','Принесите канистру в генераторную. Удерживайте E для заправки.','Отнесите лекарства к столу сортировки.','Работа подтверждена. Очки учтены.','Анализ завершён. Очки учтены.'][job]+'</div>'+(job===0?act(key('E')+'　Подтвердить работу'):''))
 if(page==1)body=pair('<div>'+tag('Смена 04')+big('До 21:00')+'Вернитесь в казармы до окончания смены.</div>',gauge('Личная квота',40,55)+gauge('Общая квота',135,165)+gauge('Штраф',20,100))
 if(page==10)body=pair('<div>'+tag('Общая работа')+big('2 из 4 колб')+'<div class="pip"><i class="on"></i><i class="on"></i><i></i><i></i></div>Далее — центрифуга</div>',tag('Этап 03')+big('Третья колба')+'Отправляйтесь в лабораторию. Заполните третью колбу по инструкции на рабочем месте.')
 if(page==11)body=pair('<div>'+tag('Мой костюм')+big('#7K4M2Q9')+tag('Записанный номер')+big('#5XT90A2')+'</div>',tag('На начало дня')+big('12 LF')+'Для замены записи наведите взгляд на номер другого костюма и нажмите F.')
 if(page==9)body=pair(rail(guide,'topic',topic),tag('Руководство сотрудника')+big(guide[topic])+articles[topic])
 if(page==12)body=pair('<div>'+tag('Система')+big('Меню МИД')+'Смена продолжается.</div>',btn('Настройки　→','setPage(13)')+btn('Выйти с сервера　→','setPage(14)')+btn('Вернуться к заданиям','setPage(0)'))
 if(page==13)body=pair('<div>'+tag('Настройки')+big('Звук')+back+'</div>',row('Громкость',vol+' %')+bar(vol)+row(btn('− 10','vol=Math.max(0,vol-10);draw()'),btn('+ 10','vol=Math.min(100,vol+10);draw()')))
 if(page==14)body=pair('<div>'+tag('Сеанс')+big('Отключиться?')+'Вернуться в текущий матч нельзя.</div>',btn('Остаться в игре','setPage(0)',true)+btn('Выйти с сервера','setPage(2)'))
 return projection(i)+'<div class="unit"><div class="lcd">'+row(tag('МИД　/　04'),'День 4　<b>16:42</b>　'+btn('☰　Меню','setPage(12)',page>=12))+'<div class="nav">'+nav+'</div>'+body+'<div class="bottom">'+row(sm('Личная 40/55　 Общая 135/165　 Штраф 20/100'),sm('Tab　Опустить'))+'</div></div></div>'
}
function panel(i){
let t=['','','Подключение','Состав смены','','','','Итоги дня','Эвакуация'][page]
let content=page==2?sm('АДРЕС СЕРВЕРА')+'<div class="field">127.0.0.1:5000</div>'+act('Подключиться　→')+sm('Введите адрес сервера и порт UDP.'):
page==3?row('Сотрудники　4 / 8','<b>✓ Карта готова</b>')+['01　Вы','02','03','04'].map((a,n)=>task(a,n?'В лобби':'Хост')).join('')+row('Один день　/　День 4','Случайный игрок')+act('Начать смену')+sm('Сменить режим　　 Играть неделю　　 Выйти'):
page==7?row('День 4　/　21:00','<b>Квота выполнена</b>')+task('Общая квота','180 / 165')+task('Личная квота','55 / 55')+task('Опоздали в казармы','1')+task('Штраф за неделю','25 / 100')+task('Ваш счёт','+5 LF　→　17 LF')+sm('До следующего дня　14 с'):
big('Сотрудники спасены')+'Сыворотка подействовала. Выход открыт.'+task('Доппельгангер после раскрытия','#5XT90A2')+sm('День 5 из 7')+act('Вернуться в лобби')
return '<div class="plate panel">'+row(tag('Doppely　/　'+['LAB OS','Терминал 04','Связь'][i]),sm('БАЗА　07'))+big(t)+content+'</div>'
}
function hud(i){
let belt='<div class="mini belt">'+['Колба','Посылка','Пусто'].map((x,n)=>'<div class="slot">'+key(n+1)+icon(n)+x+'</div>').join('')+'</div>'
if(page==5)return '<div class="wheel"><div class="ring">Помощь</div>'+['Указать','Да','Нет','Вперёд','Повторить','Ко мне','Стоп','Помощь','Номер','1','2','3','4','5'].map((x,n)=>{let a=n<9?n*2*Math.PI/9:(n-9)*2*Math.PI/5,r=n<9?49:18;return '<span class="'+(n==7?'pick':'')+'" style="left:'+(50+r*Math.sin(a))+'%;top:'+(50-r*Math.cos(a))+'%">'+x+'</span>'}).join('')+'</div><div class="mini" style="bottom:5%">'+key('Q')+'　Отпустите для жеста</div>'
let hint=page==6?'<div class="mini alarm">'+warn('Нет питания')+'<div>Ремонт　40%</div></div><div class="mini" style="top:16%">'+row('Вернитесь в казармы','<b>00:24</b>')+'</div>':'<div class="mini" style="top:56%">'+row(key('E')+'　Заправить генератор','<b>64%</b>')+bar(64)+'</div>'
return hint+'<div class="aim">'+['•','+','◇'][i]+'</div>'+belt
}
function draw(){
function menu(id,arr,k,set){let d=$(id);d.innerHTML='';arr.forEach((v,n)=>{let b=document.createElement('button');b.textContent=v;b.className=n==k?'active':'';b.onclick=()=>{set(n);draw();scrollTo(0,0)};d.append(b)})}
menu('#styles',['Сравнить',...modes],style+1,n=>style=n-1);menu('#screens',tabs,page,n=>page=n);menu('#lights',lights,light,n=>light=n)
$('main').innerHTML=modes.map((x,i)=>style>=0&&i!==style?'':'<h2>'+x+'</h2><p>'+about[i]+'</p><div class="frame"><div class="scene '+slugs[i]+((sections.includes(page)||page>=12)?' ':' world ')+['','dark','red'][light]+'">'+((sections.includes(page)||page>=12)?mid(i):[4,5,6].includes(page)?hud(i):panel(i))+'</div></div>').join('')+'<p>Концепт • иллюстрация и демонстрационные данные. Клавиши ← → меняют экран. Свет моделируется для сравнения. Вкладки и меню МИД интерактивны. Выход имитируется.</p>'
}
onkeydown=e=>{if(['ArrowLeft','ArrowRight'].includes(e.key)){page=(page+(e.key=='ArrowLeft'?14:1))%15;draw()}};draw()



