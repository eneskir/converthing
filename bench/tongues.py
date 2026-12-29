"""Lines as films have them, in many languages, and the encodings in which old files hold them."""

TONGUES = {
    "Turkish": (("cp1254",), """Bu saatte kapıyı kim çalıyor?
Işıkları söndür, bizi görmesinler.
Çok üşüyorum, içeri girebilir miyim?
Sana söylemiştim, bugün yağmur yağacak.
Hayır, öyle değil. Beni yanlış anladın.
Yarın sabah erkenden yola çıkıyoruz.
İstersen birlikte gidelim, daha güvenli olur.
Gözlüğümü bulamıyorum, masanın üstünde miydi?"""),
    "French": (("cp1252",), """Qui frappe à la porte à cette heure ?
Éteins la lumière, ils vont nous voir.
J'ai très froid, est-ce que je peux entrer ?
Je t'avais prévenu, il va pleuvoir après le dîner.
Non, ce n'est pas ça. Tu m'as mal compris.
Nous partons demain, à l'aube, près de la forêt.
Ça ne fait rien, on s'y habitue, même à la fenêtre.
Où as-tu laissé la clé ? Je l'ai cherchée partout."""),
    "German": (("cp1252",), """Wer klopft um diese Zeit an die Tür?
Mach das Licht aus, sonst können sie uns sehen.
Mir ist kalt. Darf ich hereinkommen? Es ist spät.
Ich hab's dir gesagt, heute wird es regnen, natürlich.
Nein, so ist es nicht. Du hast mich falsch verstanden, schließlich.
Wir müssen morgen früh los, noch vor fünf Uhr.
Das gehört mir nicht. Frag deinen großen Bruder.
Über die Brücke, dann nach links, zurück zum Fluß."""),
    "Spanish": (("cp1252",), """¿Quién llama a la puerta a esta hora?
Apaga la luz, que nos van a ver. ¡Rápido!
Tengo mucho frío. ¿Puedo entrar un momento?
Te lo advertí, hoy va a llover después de la cena.
No, no es así. Me has entendido mal, señor.
Mañana salimos muy temprano, antes de las cinco.
¿Dónde está la llave? La busqué en todas partes.
El niño se quedó dormido en el sillón, qué sueño."""),
    "Portuguese": (("cp1252",), """Quem está batendo à porta a esta hora?
Apague a luz, senão eles vão nos ver.
Estou com muito frio. Não posso entrar?
Eu avisei, hoje vai chover depois do almoço, então vá.
Não, não é isso. Você me entendeu mal.
Amanhã saímos cedo, antes das cinco da manhã.
Onde está a chave? Já procurei em todo lugar, até lá.
As crianças já estão dormindo, é tarde, irmão."""),
    "Italian": (("cp1252",), """Chi bussa alla porta a quest'ora? Perché non dormi?
Spegni la luce, così non ci vedono. È tardi.
Ho molto freddo. Posso entrare? Fuori è già buio.
Te l'avevo detto, oggi pioverà di più.
No, non è così. Mi hai capito male, cioè niente.
Domani partiamo presto, però la città è lontana.
Dov'è la chiave? L'ho cercata dappertutto, laggiù."""),
    "Swedish": (("cp1252",), """Vem är det som knackar på dörren så här dags?
Släck ljuset, annars ser de oss. Skynda på!
Jag fryser. Får jag komma in? Det är kallt här ute.
Jag sa ju det, i dag ska det regna hela kvällen, så är det.
Nej, så är det inte. Du har missförstått mig.
Vi åker tidigt i morgon, före klockan fem på morgonen.
Var är nyckeln? Jag har letat överallt, även där nere."""),
    "Danish": (("cp1252",), """Hvem er det, der banker på døren så sent på aftenen?
Sluk lyset, ellers kan de se os. Løb, så hurtigt du kan!
Jeg fryser. Må jeg komme ind? Det er så koldt udenfor.
Nej, sådan er det ikke. Du har misforstået mig, kære ven.
Vi rejser tidligt i morgen, før klokken fem, når det er mørkt.
Hvor er nøglen? Jeg har ledt overalt, også på gården."""),
    "Icelandic": (("cp1252",), """Hver er að banka á dyrnar á þessum tíma?
Slökktu ljósið, annars sjá þeir okkur.
Mér er kalt. Má ég koma inn? Það er dimmt úti.
Ég sagði þér það, í dag á að rigna.
Nei, þannig er það ekki. Þú misskildir mig.
Við förum snemma á morgun, fyrir klukkan fimm."""),
    "Polish": (("cp1250",), """Kto puka do drzwi o tej porze?
Zgaś światło, bo nas zobaczą. Szybciej!
Jest mi zimno. Czy mogę wejść? Późno już.
Mówiłem ci, że dzisiaj będzie padać.
Nie, to nie tak. Źle mnie zrozumiałeś.
Jutro wyjeżdżamy wcześnie, przed piątą rano.
Gdzie jest klucz? Szukałam go wszędzie, nawet tam."""),
    "Czech": (("cp1250",), """Kdo to v tuhle hodinu klepe na dveře?
Zhasni světlo, nebo nás uvidí. Rychle!
Je mi zima. Můžu dovnitř? Už je pozdě.
Říkal jsem ti, že dneska bude pršet.
Ne, tak to není. Špatně jsi mě pochopil.
Zítra vyjíždíme brzy, ještě před pátou.
Kde je klíč? Hledala jsem ho všude, i támhle."""),
    "Hungarian": (("cp1250",), """Ki kopog az ajtón ilyen késő este?
Oltsd le a lámpát, különben meglátnak minket.
Nagyon fázom. Bejöhetek? Már sötét van.
Megmondtam, hogy ma esni fog az eső.
Nem, nem így van. Félreértettél engem.
Holnap korán indulunk, még öt óra előtt.
Hol van a kulcs? Mindenütt kerestem, a tűzhelynél is."""),
    "Croatian": (("cp1250",), """Tko kuca na vrata u ovo doba? Tišina!
Ugasi svjetlo, inače će nas vidjeti. Požuri!
Hladno mi je. Mogu li ući? Već je kasno, čovječe.
Rekao sam ti da će danas padati kiša, đavole.
Ne, nije tako. Krivo si me shvatio, žao mi je.
Sutra krećemo rano, prije pet, još će biti mrak.
Gdje je ključ? Tražila sam ga svuda, čak i u kući."""),
    "Romanian": (("cp1250",), """Cine bate la u\N{LATIN SMALL LETTER S WITH CEDILLA}ă la ora asta?
Stinge lumina, altfel ne văd. Repede, vă rog!
Mi-e foarte frig. Pot să intru? E târziu şi întuneric.
Ţi-am spus eu că astăzi o să plouă toată ziua.
Nu, nu e aşa. M-ai înţeles greşit, băiete.
Mâine plecăm devreme, înainte de ora cinci dimineaţa.
Unde este cheia? Am căutat-o peste tot, şi în pădure."""),
    "Lithuanian": (("cp1257",), """Kas tokiu metu beldžiasi į duris?
Užgesink šviesą, antraip jie mus pamatys.
Man labai šalta. Ar galiu įeiti? Jau vėlu.
Sakiau tau, kad šiandien lis visą dieną.
Ne, taip nėra. Tu mane neteisingai supratai, žmogau.
Rytoj išvykstame anksti, dar prieš penktą valandą."""),
    "Estonian": (("cp1257",), """Kes koputab sellisel kellaajal uksele? Öö on käes.
Kustuta tuli ära, muidu nad näevad meid.
Mul on külm. Kas ma võin sisse tulla? Väljas on pime.
Ma ütlesin sulle, et täna hakkab vihma sadama.
Ei, see pole nii. Sa said minust valesti aru, sõber.
Homme sõidame vara, enne kella viit, üle jõe."""),
    "Russian": (("cp1251", "koi8_r"), """Кто стучит в дверь в такое время?
Выключи свет, а то нас увидят. Быстрее!
Мне холодно. Можно войти? Уже поздно.
Я же говорил, что сегодня будет дождь.
Нет, это не так. Ты меня неправильно понял.
Завтра выезжаем рано, ещё до пяти утра.
Где ключ? Я искала его повсюду, даже там."""),
    "Ukrainian": (("cp1251", "koi8_u"), """Хто стукає у двері о такій порі?
Вимкни світло, бо нас побачать. Швидше!
Мені холодно. Можна увійти? Вже пізно.
Я ж казав, що сьогодні буде дощ.
Ні, це не так. Ти мене неправильно зрозумів.
Завтра їдемо рано, ще до п'ятої ранку.
Де ключ? Я шукала його всюди, навіть біля річки."""),
    "Bulgarian": (("cp1251",), """Кой чука на вратата по това време?
Угаси лампата, иначе ще ни видят. Бързо!
Студено ми е. Може ли да вляза? Късно е вече.
Казах ти, че днес ще вали дъжд.
Не, не е така. Ти ме разбра погрешно.
Утре тръгваме рано, още преди пет часа.
Къде е ключът? Търсих го навсякъде, дори и там."""),
    "Greek": (("cp1253",), """Ποιος χτυπάει την πόρτα τέτοια ώρα;
Σβήσε το φως, αλλιώς θα μας δουν. Γρήγορα!
Κρυώνω πολύ. Μπορώ να μπω μέσα; Είναι αργά.
Σου το είπα ότι σήμερα θα βρέξει.
Όχι, δεν είναι έτσι. Με κατάλαβες λάθος.
Αύριο φεύγουμε νωρίς, πριν από τις πέντε.
Πού είναι το κλειδί; Το έψαξα παντού."""),
    "Hebrew": (("cp1255",), """מי דופק בדלת בשעה כזאת?
תכבה את האור, אחרת הם יראו אותנו.
קר לי. אפשר להיכנס? כבר מאוחר.
אמרתי לך שהיום ירד גשם.
לא, זה לא ככה. לא הבנת אותי נכון.
מחר יוצאים מוקדם, עוד לפני חמש.
איפה המפתח? חיפשתי אותו בכל מקום."""),
    "Arabic": (("cp1256",), """من يطرق الباب في هذا الوقت؟
أطفئ النور وإلا سيروننا. بسرعة!
أشعر بالبرد. هل يمكنني الدخول؟ الوقت متأخر.
قلت لك إن المطر سينزل اليوم.
لا، ليس الأمر كذلك. لقد فهمتني خطأ.
غدا نغادر مبكرا، قبل الساعة الخامسة.
أين المفتاح؟ بحثت عنه في كل مكان."""),
    "Thai": (("cp874",), """ใครมาเคาะประตูเวลานี้
ปิดไฟเร็วเข้า เดี๋ยวพวกเขาจะเห็นเรา
ฉันหนาวมาก ขอเข้าไปได้ไหม ดึกแล้วนะ
ฉันบอกแล้วว่าวันนี้ฝนจะตก
ไม่ใช่ ไม่ใช่อย่างนั้น คุณเข้าใจฉันผิด
พรุ่งนี้เราจะออกเดินทางแต่เช้า ก่อนตีห้า"""),
    "simplified Chinese": (("gbk", "gb18030"), """这么晚了，是谁在敲门？
快把灯关掉，不然他们会看见我们。
我很冷，可以进来吗？天已经黑了。
我告诉过你，今天会下雨。
不，不是那样的。你误会我了。
明天我们很早就出发，五点以前。
钥匙在哪里？我到处都找过了。"""),
    "traditional Chinese": (("big5", "big5hkscs"), """這麼晚了，是誰在敲門？
快把燈關掉，不然他們會看見我們。
我很冷，可以進來嗎？天已經黑了。
我告訴過你，今天會下雨。
不，不是那樣的。你誤會我了。
明天我們很早就出發，五點以前。
鑰匙在哪裡？我到處都找過了。"""),
    "Japanese": (("cp932", "euc_jp"), """こんな時間に誰がドアを叩いているの？
早く電気を消して。見つかってしまうよ。
とても寒いんです。中に入ってもいいですか？
言ったでしょう、今日は雨が降るって。
いや、そうじゃない。君は誤解しているんだ。
明日は早く出発します。五時前です。
鍵はどこ？あちこち探したのに。"""),
    "Korean": (("cp949",), """이 시간에 누가 문을 두드리는 거야?
빨리 불을 꺼. 안 그러면 우리를 볼 거야.
너무 추워요. 들어가도 될까요? 벌써 늦었어요.
오늘 비가 온다고 말했잖아.
아니, 그런 게 아니야. 넌 나를 오해했어.
내일은 일찍 출발합니다. 다섯 시 전에요.
열쇠가 어디 있지? 여기저기 다 찾아봤는데."""),
}
