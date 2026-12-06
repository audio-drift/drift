#include <QCoreApplication>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonArray>
#include <cstring>
#include <cstdio>
int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    for (const char *num : {"1e400","-1e400","-0","-0.0","123456789012345678901234567890","9007199254740993","2.2250738585072011e-308","4.9e-324","1e-400","-9223372036854775809","9223372036854775807","18446744073709551615","0.1","1.0000000000000002","7.0e1","1E2","01","1.","-","\"5\"","true","null"}) {
        QJsonParseError err; auto d = QJsonDocument::fromJson(QByteArray("{\"a\":") + num + "}", &err);
        double v = d.object().value("a").toDouble(); unsigned long long b; memcpy(&b,&v,8);
        printf("%-32s null=%d bits=%016llx %.17g type=%d\n", num, d.isNull(), b, v, (int)d.object().value("a").type());
    }
    int lo=1, hi=100000; while (lo<hi) { int m=(lo+hi+1)/2; if (!QJsonDocument::fromJson(QByteArray(m,'[')+QByteArray(m,']')).isNull()) lo=m; else hi=m-1; }
    printf("max array depth=%d\n", lo);
    lo=1; hi=100000; while (lo<hi) { int m=(lo+hi+1)/2; QByteArray s; for(int i=0;i<m;i++) s+="{\"a\":"; s+="1"; s+=QByteArray(m,'}'); if (!QJsonDocument::fromJson(s).isNull()) lo=m; else hi=m-1; }
    printf("max object depth=%d\n", lo);
    static const char *prs[][2] = {{"ı","i"},{"ı","I"},{"İ","i"},{"ſ","s"},{"µ","μ"},{"ẞ","ß"},{"ꭰ","Ꭰ"},{"ǅ","ǆ"},{"ΐ","ΐ"}};
    for (auto &pr : prs)
        printf("ci %s %s = %d\n", pr[0], pr[1], QString::fromUtf8(pr[0]).compare(QString::fromUtf8(pr[1]), Qt::CaseInsensitive));
    for (const char *s : {"\xc2\xa0" "5", "5\xe3\x80\x80", "- 5", "+-5", "00012", "-0", "2147483647", "2147483648", "-2147483648", "\n12\n", "\v3", "\x1f" "3"})
        printf("toInt([%s])=%d\n", s, QString::fromUtf8(s).toInt());
    auto d = QJsonDocument::fromJson("{\"t\":\"x\\ud800y\"}"); auto t = d.object().value("t").toString(); printf("lone: len=%d unit1=%04x\n", (int)t.size(), t.at(1).unicode());
    auto e = QJsonDocument::fromJson("{\"t\":\"\\ud83d\\ude00\"}"); printf("pair len=%d\n", (int)e.object().value("t").toString().size());
}
