use std::collections::BTreeMap;

use adapter_store::SqliteStore;
use app::ports::persistence::PronunciationDictRepository;
use domain::ids::DictId;
use domain::pronunciation::{DictContent, Ipa, PronunciationDict, Respelling, Term};
use uuid::Uuid;

#[tokio::test]
async fn pronunciation_dict_round_trips_through_sqlite() {
    let store = SqliteStore::open_in_memory().unwrap();

    let mut respelling_entries = BTreeMap::new();
    respelling_entries.insert(
        Term::parse("Ruby").unwrap(),
        Respelling::parse("ROO-by").unwrap(),
    );
    let respelling_dict = PronunciationDict::new(
        DictId::from_uuid(Uuid::from_u128(1)),
        "respellings",
        DictContent::Respelling(respelling_entries),
    )
    .unwrap();

    let mut ipa_entries = BTreeMap::new();
    ipa_entries.insert(Term::parse("Ruby").unwrap(), Ipa::parse("ˈruːbi").unwrap());
    let ipa_dict = PronunciationDict::new(
        DictId::from_uuid(Uuid::from_u128(2)),
        "ipa",
        DictContent::Ipa(ipa_entries),
    )
    .unwrap();

    store.save(&respelling_dict).await.unwrap();
    store.save(&ipa_dict).await.unwrap();

    let reloaded = store.get(respelling_dict.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, respelling_dict);
    assert!(matches!(reloaded.content(), DictContent::Respelling(_)));

    let reloaded = store.get(ipa_dict.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, ipa_dict);
    assert!(matches!(reloaded.content(), DictContent::Ipa(_)));

    let mut all = store.list().await.unwrap();
    all.sort_by_key(PronunciationDict::id);
    assert_eq!(all, vec![respelling_dict.clone(), ipa_dict]);

    store.delete(respelling_dict.id()).await.unwrap();
    assert!(store.get(respelling_dict.id()).await.unwrap().is_none());
    assert_eq!(store.list().await.unwrap().len(), 1);
}
